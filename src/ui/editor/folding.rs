use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use eframe::egui::{self, Rect, text::Galley};

use crate::script;

#[derive(Default)]
pub(super) struct Folds {
    source: Option<String>,
    ends: BTreeMap<usize, usize>,
    collapsed: BTreeSet<usize>,
    view: Option<Arc<VisibleLines>>,
}

#[derive(Default)]
pub(super) struct FoldLayout {
    revision: Option<(Arc<Galley>, Arc<VisibleLines>)>,
    result: Option<Arc<Galley>>,
}

pub(super) struct VisibleLines {
    lines: Vec<usize>,
}

impl Folds {
    pub(super) fn update(&mut self, source: &str) {
        if self.source.as_deref().is_some_and(|old| old != source) {
            self.build(source);
        }
    }

    fn build(&mut self, source: &str) {
        let starts = line_starts(source);
        let previous = self.source.replace(source.to_owned());
        let previous_lines = previous.as_deref().map(line_starts).unwrap_or_default();
        self.ends.clear();
        for bytes in script::folding_ranges(source) {
            let start = line_number(&starts, bytes.start);
            let mut end = line_number(&starts, bytes.end.saturating_sub(1));
            let remaining = source[bytes.end..].split('\n').next().unwrap_or_default();
            if !remaining
                .trim_start_matches(|c: char| c.is_whitespace() || c == ';')
                .is_empty()
            {
                end = end.saturating_sub(1);
            }
            if end > start {
                self.ends
                    .entry(start)
                    .and_modify(|old| *old = end.max(*old))
                    .or_insert(end);
            }
        }
        if let Some(previous) = previous {
            let same_head = |old: usize, new: usize| {
                self.ends.contains_key(&new)
                    && line_text(&previous, &previous_lines, old) == line_text(source, &starts, new)
            };
            let delta = starts.len() as isize - previous_lines.len() as isize;
            self.collapsed = self
                .collapsed
                .iter()
                .filter_map(|&line| {
                    if same_head(line, line) {
                        return Some(line);
                    }
                    let shifted = line.checked_add_signed(delta)?;
                    same_head(line, shifted).then_some(shifted)
                })
                .collect();
        }
        self.recompute();
    }

    pub(super) fn initialize(&mut self, source: &str) {
        if self.source.as_deref() != Some(source) {
            self.build(source);
        }
    }

    pub(super) fn can_fold(&self, line: usize) -> bool {
        self.ends.contains_key(&line)
    }

    pub(super) fn hidden_count(&self, line: usize) -> Option<usize> {
        self.collapsed
            .contains(&line)
            .then(|| self.ends[&line] - line)
    }

    pub(super) fn toggle(&mut self, line: usize) -> Option<usize> {
        let (&header, &end) = self
            .ends
            .range(..=line)
            .rev()
            .find(|(_, end)| **end >= line)?;
        if !self.collapsed.remove(&header) {
            self.collapsed.insert(header);
        }
        self.recompute();
        Some(
            if line > header && self.collapsed.contains(&header) && line <= end {
                header
            } else {
                line
            },
        )
    }

    pub(super) fn collapse_all(&mut self) {
        self.collapsed = self.ends.keys().copied().collect();
        self.recompute();
    }

    pub(super) fn expand_all(&mut self) {
        self.collapsed.clear();
        self.view = None;
    }

    pub(super) fn reveal(&mut self, line: usize) {
        let count = self.collapsed.len();
        self.collapsed
            .retain(|&start| line <= start || line > self.ends[&start]);
        if self.collapsed.len() != count {
            self.recompute();
        }
    }

    pub(super) fn view(&self) -> Option<&Arc<VisibleLines>> {
        self.view.as_ref()
    }

    fn recompute(&mut self) {
        self.view = None;
        if self.collapsed.is_empty() {
            return;
        }
        let Some(source) = &self.source else {
            return;
        };
        let count = source.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let mut skip_to = 0;
        let mut lines = Vec::new();
        for line in 0..count {
            if line >= skip_to {
                lines.push(line);
            }
            if self.collapsed.contains(&line) {
                skip_to = skip_to.max(self.ends[&line] + 1);
            }
        }
        self.view = Some(Arc::new(VisibleLines { lines }));
    }
}

impl VisibleLines {
    pub(super) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(super) fn actual(&self, visual: usize) -> usize {
        self.lines[visual.min(self.len() - 1)]
    }

    pub(super) fn visual(&self, line: usize) -> usize {
        self.lines
            .partition_point(|&shown| shown <= line)
            .saturating_sub(1)
    }

    pub(super) fn adjacent(&self, line: usize, down: bool) -> Option<usize> {
        let visual = self.visual(line);
        let target = if down {
            visual.checked_add(1)
        } else {
            visual.checked_sub(1)
        }?;
        self.lines.get(target).copied()
    }
}

impl FoldLayout {
    pub(super) fn project(
        &mut self,
        base: Arc<Galley>,
        visible: &Arc<VisibleLines>,
    ) -> Arc<Galley> {
        if let Some((old_base, old_view)) = &self.revision
            && Arc::ptr_eq(old_base, &base)
            && Arc::ptr_eq(old_view, visible)
            && let Some(result) = &self.result
        {
            return Arc::clone(result);
        }
        let mut projected = (*base).clone();
        let mut hidden_height = 0.0;
        let mut next_visible = visible.lines.iter().peekable();
        projected.mesh_bounds = Rect::NOTHING;
        projected.num_vertices = 0;
        projected.num_indices = 0;
        projected.rect.max.x = 0.0;
        for (line, row) in projected.rows.iter_mut().enumerate() {
            row.pos.y -= hidden_height;
            if next_visible.next_if_eq(&&line).is_none() {
                // Keep the glyph count and newline for TextEdit's canonical cursor offsets.
                let content = Arc::make_mut(&mut row.row);
                hidden_height += content.size.y;
                content.size = egui::Vec2::ZERO;
                content.visuals = Default::default();
            } else {
                projected.rect.max.x = projected.rect.max.x.max(row.rect().right());
                projected.mesh_bounds = projected
                    .mesh_bounds
                    .union(row.visuals.mesh_bounds.translate(row.pos.to_vec2()));
                projected.num_vertices += row.visuals.mesh.vertices.len();
                projected.num_indices += row.visuals.mesh.indices.len();
            }
        }
        projected.rect.max.y = (projected.rect.max.y - hidden_height).max(0.0);
        let result = Arc::new(projected);
        self.revision = Some((base, Arc::clone(visible)));
        self.result = Some(Arc::clone(&result));
        result
    }
}

fn line_starts(source: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(source.match_indices('\n').map(|(index, _)| index + 1))
        .collect()
}

fn line_number(starts: &[usize], byte: usize) -> usize {
    starts
        .partition_point(|&start| start <= byte)
        .saturating_sub(1)
}

fn line_text<'a>(source: &'a str, starts: &[usize], line: usize) -> Option<&'a str> {
    let start = *starts.get(line)?;
    let end = starts.get(line + 1).copied().unwrap_or(source.len());
    source.get(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_nested_sql_and_plsql_with_real_line_mappings() {
        let source = "begin\n  if 1 = 1 then\n    dbms_output.put_line(q'[end if;]');\n  end if;\n  null;\nend;\n/\nselect 1 from dual;\n";
        let mut folds = Folds::default();
        folds.initialize(source);
        assert_eq!(folds.toggle(2), Some(1));
        let view = folds.view().unwrap();
        assert_eq!(folds.hidden_count(1), Some(2));
        assert_eq!(view.lines, [0, 1, 4, 5, 6, 7, 8]);
        assert_eq!(view.adjacent(1, true), Some(4));
        assert_eq!(view.adjacent(4, false), Some(1));
        folds.update(&format!("-- comment\n{source}"));
        assert_eq!(folds.hidden_count(2), Some(2));
        folds.reveal(3);
        assert!(folds.view().is_none());
    }

    #[test]
    fn closing_line_remains_visible_when_shared_with_another_statement() {
        let mut folds = Folds::default();
        folds.initialize("select\n  1\nfrom dual; select 2 from dual;");
        folds.collapse_all();
        assert_eq!(folds.view().unwrap().lines, [0, 2]);
    }

    #[test]
    fn projection_retains_text_offsets_and_reduces_painted_height() {
        let context = egui::Context::default();
        let mut frame = context.run_ui(egui::RawInput::default(), |ui| {
            let source = "select\n  '😀'\nfrom dual;\nselect 2 from dual;";
            let base = ui.fonts_mut(|fonts| {
                fonts.layout_no_wrap(
                    source.into(),
                    egui::FontId::monospace(12.0),
                    egui::Color32::BLACK,
                )
            });
            let mut folds = Folds::default();
            folds.initialize(source);
            folds.collapse_all();
            let mut cache = FoldLayout::default();
            let view = folds.view().unwrap();
            let folded = cache.project(Arc::clone(&base), view);
            assert_eq!(folded.end(), base.end());
            assert_eq!(folded.text(), source);
            assert!(folded.rect.height() < base.rect.height());
            assert!(folded.rows[1].visuals.mesh.indices.is_empty());
            assert!(!folded.rows[3].visuals.mesh.indices.is_empty());
            assert!(Arc::ptr_eq(&folded, &cache.project(base, view)));
        });
        frame.textures_delta.clear();
    }
}
