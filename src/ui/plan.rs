use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, RichText, Ui};

use crate::oracle::PlanNode;

use super::bar_frame;

pub(super) struct PlanTree {
    nodes: Vec<PlanNode>,
    roots: Vec<usize>,
    children: BTreeMap<u32, Vec<usize>>,
    collapsed: BTreeSet<u32>,
    selected: usize,
    truncated: bool,
    pub(super) show_details: bool,
    show_predicates: bool,
}

impl PlanTree {
    pub(super) fn new(nodes: Vec<PlanNode>, truncated: bool) -> Self {
        let ids: BTreeSet<_> = nodes.iter().map(|node| node.id).collect();
        let mut children: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        let mut roots = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            if let Some(parent) = node
                .parent_id
                .filter(|parent| *parent < node.id && ids.contains(parent))
            {
                children.entry(parent).or_default().push(index);
            } else {
                roots.push(index);
            }
        }
        for siblings in children.values_mut() {
            siblings.sort_by_key(|&index| nodes[index].position.unwrap_or(nodes[index].id));
        }
        Self {
            nodes,
            roots,
            children,
            collapsed: BTreeSet::new(),
            selected: 0,
            truncated,
            show_details: true,
            show_predicates: false,
        }
    }

    fn visible(&self) -> Vec<(usize, usize)> {
        let mut visible = Vec::new();
        let mut stack: Vec<_> = self.roots.iter().rev().map(|&index| (index, 0)).collect();
        while let Some((index, depth)) = stack.pop() {
            visible.push((index, depth));
            let id = self.nodes[index].id;
            if !self.collapsed.contains(&id)
                && let Some(children) = self.children.get(&id)
            {
                stack.extend(children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        visible
    }

    fn collapse(&mut self, branch: Option<usize>) {
        if let Some(index) = branch {
            self.collapsed.insert(self.nodes[index].id);
            if !self.visible().iter().any(|&(row, _)| row == self.selected) {
                self.selected = index;
            }
        } else {
            // Each visible step belongs to the most recent root in tree order.
            let mut root = self.selected;
            for (index, depth) in self.visible() {
                if depth == 0 {
                    root = index;
                }
                if index == self.selected {
                    break;
                }
            }
            self.selected = root;
            self.collapsed = self.children.keys().copied().collect();
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if self.nodes.is_empty() {
            ui.label("Oracle returned an empty plan.");
            return;
        }
        bar_frame(ui, 6, 3).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Expand All").clicked() {
                    self.collapsed.clear();
                }
                if ui.small_button("Collapse All").clicked() {
                    self.collapse(None);
                }
                if self.truncated {
                    ui.label("Plan step limit reached.");
                }
            });
        });
        if self.show_details {
            egui::Panel::right("plan-properties")
                .default_size(235.0)
                .size_range(160.0..=(ui.available_width() * 0.62).max(160.0))
                .resizable(true)
                .frame(
                    egui::Frame::new()
                        .inner_margin(4)
                        .fill(ui.visuals().extreme_bg_color),
                )
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.show_predicates, false, "Properties");
                        ui.selectable_value(&mut self.show_predicates, true, "Predicates");
                    });
                    let step = &self.nodes[self.selected];
                    ui.push_id((step.id, self.show_predicates), |ui| {
                        properties(ui, step, self.show_predicates);
                    });
                });
        }
        let visible = self.visible();
        let mut collapse = None;
        egui::ScrollArea::both()
            .id_salt("plan-tree")
            .auto_shrink([false, false])
            .show_rows(ui, 20.0, visible.len(), |ui, rows| {
                for (index, depth) in visible[rows].iter().copied() {
                    let node = &self.nodes[index];
                    ui.push_id(node.id, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(depth.min(48) as f32 * 13.0);
                            if self.children.contains_key(&node.id) {
                                let is_collapsed = self.collapsed.contains(&node.id);
                                let arrow = if is_collapsed { "+" } else { "−" };
                                let hint = if is_collapsed {
                                    "Expand step"
                                } else {
                                    "Collapse step"
                                };
                                if ui.small_button(arrow).on_hover_text(hint).clicked() {
                                    if is_collapsed {
                                        self.collapsed.remove(&node.id);
                                    } else {
                                        collapse = Some(index);
                                    }
                                }
                            } else {
                                ui.add_space(18.0);
                            }
                            let mut operation = format!("{}   {}", node.id, node.operation);
                            for detail in [node.options.as_deref(), node.object_name.as_deref()]
                                .into_iter()
                                .flatten()
                            {
                                operation.push(' ');
                                operation.push_str(detail);
                            }
                            if ui
                                .selectable_label(self.selected == index, operation)
                                .clicked()
                            {
                                self.selected = index;
                            }
                        });
                    });
                }
            });
        if let Some(index) = collapse {
            self.collapse(Some(index));
        }
    }
}

fn properties(ui: &mut Ui, node: &PlanNode, predicates: bool) {
    ui.label(RichText::new(format!("Step {}", node.id)).strong());
    ui.separator();
    if predicates {
        egui::ScrollArea::vertical().show(ui, |ui| {
            if node.access_predicates.is_none() && node.filter_predicates.is_none() {
                ui.weak("No predicates for this step.");
            }
            for (label, value) in [
                ("Access Predicates", node.access_predicates.as_deref()),
                ("Filter Predicates", node.filter_predicates.as_deref()),
            ] {
                if let Some(value) = value {
                    ui.label(RichText::new(label).strong());
                    ui.add(
                        egui::Label::new(RichText::new(value).monospace())
                            .selectable(true)
                            .wrap(),
                    );
                }
            }
        });
        return;
    }
    egui::ScrollArea::both().show(ui, |ui| {
        egui::Grid::new("plan-step-properties")
            .num_columns(2)
            .striped(true)
            .show(ui, |ui| {
                for (label, value) in [
                    ("Operation", Some(node.operation.as_str())),
                    ("Options", node.options.as_deref()),
                    ("Schema", node.object_owner.as_deref()),
                    ("Object", node.object_name.as_deref()),
                    ("Type", node.object_type.as_deref()),
                    ("Rows", node.cardinality.as_deref()),
                    ("Bytes", node.bytes.as_deref()),
                    ("Cost", node.cost.as_deref()),
                    ("CPU Cost", node.cpu_cost.as_deref()),
                    ("I/O Cost", node.io_cost.as_deref()),
                    ("Temp Space", node.temp_space.as_deref()),
                ] {
                    if let Some(value) = value {
                        ui.label(label);
                        ui.add(egui::Label::new(value).selectable(true));
                        ui.end_row();
                    }
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: u32, parent_id: Option<u32>) -> PlanNode {
        PlanNode {
            id,
            parent_id,
            operation: "TABLE ACCESS".into(),
            position: None,
            options: None,
            object_owner: None,
            object_name: None,
            object_type: None,
            cost: None,
            cardinality: None,
            bytes: None,
            cpu_cost: None,
            io_cost: None,
            temp_space: None,
            access_predicates: Some("ID = 1".into()),
            filter_predicates: None,
        }
    }

    #[test]
    fn collapsing_a_branch_keeps_the_details_on_a_visible_step_in_the_same_tree() {
        let mut tree = PlanTree::new(
            vec![
                step(0, None),
                step(1, Some(0)),
                step(4, None),
                step(5, Some(4)),
                step(6, Some(5)),
            ],
            false,
        );
        tree.selected = 4;
        tree.collapse(Some(0));
        assert_eq!(tree.selected, 4);
        tree.collapse(Some(3));
        assert_eq!(tree.selected, 3);
        tree.collapse(None);
        assert_eq!(tree.selected, 2);
        assert_eq!(tree.visible(), [(0, 0), (2, 0)]);
    }
}
