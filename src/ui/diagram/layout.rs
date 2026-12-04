use std::{cmp::Reverse, collections::VecDeque};

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

use crate::oracle::diagram::{Catalog, Table};

pub(super) const TABLE_WIDTH: f32 = 308.0;
pub(super) const HEADER: f32 = 38.0;
pub(super) const ROW: f32 = 24.0;
pub(super) const SUMMARY: f32 = 24.0;
const COLUMN_GAP: f32 = 100.0;
const ROW_GAP: f32 = 34.0;
const GROUP_GAP: f32 = 84.0;
const MIN_GROUP_ROW_WIDTH: f32 = 1100.0;
const FOCUS_LINK_THRESHOLD: usize = 1500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Columns {
    #[default]
    Auto,
    All,
    Keys,
    Names,
}

impl Columns {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::All => "All columns",
            Self::Keys => "Key columns",
            Self::Names => "Table names",
        }
    }
}

pub(super) struct CardRows {
    regular: Vec<usize>,
    preview: Vec<usize>,
    total: usize,
}

#[derive(Clone, Copy)]
pub(super) struct VisibleRows<'a> {
    pub columns: &'a [usize],
    pub hidden: usize,
}

impl VisibleRows<'_> {
    pub fn height(self) -> f32 {
        HEADER + ROW * self.columns.len() as f32 + if self.hidden > 0 { SUMMARY } else { 0.0 }
    }
}

impl CardRows {
    fn new(table: &Table, columns: Columns) -> Self {
        let total = table.columns.len();
        let is_key = |index: usize| !table.columns[index].key_label().is_empty();
        let regular: Vec<_> = match columns {
            Columns::Names => Vec::new(),
            Columns::Keys => (0..total).filter(|&index| is_key(index)).collect(),
            Columns::All => (0..total).collect(),
            Columns::Auto if total > 7 => {
                let mut visible: Vec<_> = (0..total)
                    .filter(|&index| is_key(index))
                    .chain((0..total).filter(|&index| !is_key(index)))
                    .take(7)
                    .collect();
                visible.sort_unstable();
                visible
            }
            Columns::Auto => (0..total).collect(),
        };
        let mut preview: Vec<_> = regular
            .iter()
            .copied()
            .filter(|&index| is_key(index))
            .take(3)
            .collect();
        if preview.is_empty() {
            preview.extend(regular.iter().copied().take(2));
        }
        Self {
            regular,
            preview,
            total,
        }
    }

    pub fn visible(&self, zoom: f32) -> VisibleRows<'_> {
        let columns = if zoom >= 0.70 {
            self.regular.as_slice()
        } else if zoom >= 0.39 {
            self.preview.as_slice()
        } else {
            &[]
        };
        VisibleRows {
            columns,
            hidden: self.total - columns.len(),
        }
    }

    fn height(&self) -> f32 {
        self.visible(1.0).height().max(self.visible(0.6).height())
    }
}

pub(super) struct PlacedLink {
    pub id: usize,
    pub lane: f32,
}

struct Group {
    layers: Vec<Vec<usize>>,
    heights: Vec<f32>,
    size: Vec2,
}

#[derive(Default)]
pub(super) struct Layout {
    pub cards: Vec<Option<Rect>>,
    pub rows: Vec<CardRows>,
    pub size: Vec2,
    links: Vec<PlacedLink>,
    incident: Vec<Vec<usize>>,
}

impl Layout {
    pub fn arrange(
        catalog: &Catalog,
        selected: &[bool],
        columns: Columns,
        overrides: &[Option<Columns>],
    ) -> Self {
        let mut layout = Self {
            cards: vec![None; catalog.tables.len()],
            rows: catalog
                .tables
                .iter()
                .enumerate()
                .map(|(id, table)| {
                    CardRows::new(
                        table,
                        overrides.get(id).copied().flatten().unwrap_or(columns),
                    )
                })
                .collect(),
            incident: vec![Vec::new(); catalog.tables.len()],
            ..Self::default()
        };
        let mut neighbors = vec![Vec::new(); catalog.tables.len()];
        for (relationship, link) in catalog.relationships.iter().enumerate() {
            if !selected[link.child] || !selected[link.parent] {
                continue;
            }
            let id = layout.links.len();
            layout.links.push(PlacedLink {
                id: relationship,
                lane: 0.0,
            });
            layout.incident[link.child].push(id);
            if link.child != link.parent {
                layout.incident[link.parent].push(id);
                neighbors[link.child].push(link.parent);
                neighbors[link.parent].push(link.child);
            }
        }
        let pair = |item: &PlacedLink| {
            let link = &catalog.relationships[item.id];
            (link.child, link.parent)
        };
        for parallel in layout.links.chunk_by_mut(|a, b| pair(a) == pair(b)) {
            let middle = (parallel.len() - 1) as f32 * 0.5;
            for (lane, link) in parallel.iter_mut().enumerate() {
                link.lane = lane as f32 - middle;
            }
        }
        for adjacent in &mut neighbors {
            adjacent.sort_unstable();
            adjacent.dedup();
        }
        // Start each group at a table with the most links, then place neighbors in layers.
        let mut roots: Vec<_> = (0..catalog.tables.len()).filter(|&i| selected[i]).collect();
        roots.sort_unstable_by_key(|&index| (Reverse(neighbors[index].len()), index));
        let mut seen = vec![false; catalog.tables.len()];
        let mut groups = Vec::new();
        for root in roots {
            if seen[root] {
                continue;
            }
            let group = Group::new(&layout.rows, layers(root, &neighbors, &mut seen));
            groups.push(group.balance(&layout.rows));
        }

        // A fixed row width stacks disconnected groups into a long strip in large schemas.
        let area = groups
            .iter()
            .map(|group| (group.size.x + GROUP_GAP) * (group.size.y + GROUP_GAP))
            .sum::<f32>();
        let widest = groups.iter().map(|group| group.size.x).fold(0.0, f32::max);
        let row_width = (area * 1.4).sqrt().max(widest).max(MIN_GROUP_ROW_WIDTH);
        groups.sort_by(|a, b| b.size.y.total_cmp(&a.size.y));
        let mut origin = Pos2::ZERO;
        let mut shelf_height: f32 = 0.0;
        for group in groups {
            if origin.x > 0.0 && origin.x + group.size.x > row_width {
                origin = pos2(0.0, origin.y + shelf_height + GROUP_GAP);
                shelf_height = 0.0;
            }
            for (column, (layer, layer_height)) in
                group.layers.into_iter().zip(group.heights).enumerate()
            {
                let x = origin.x + column as f32 * (TABLE_WIDTH + COLUMN_GAP);
                let mut y = origin.y + (group.size.y - layer_height) * 0.5;
                for id in layer {
                    let height = layout.rows[id].height();
                    layout.cards[id] =
                        Some(Rect::from_min_size(pos2(x, y), vec2(TABLE_WIDTH, height)));
                    y += height + ROW_GAP;
                }
            }
            layout.size = layout.size.max(origin.to_vec2() + group.size);
            shelf_height = shelf_height.max(group.size.y);
            origin.x += group.size.x + GROUP_GAP;
        }
        layout
    }

    pub fn relationship_count(&self) -> usize {
        self.links.len()
    }

    pub fn focuses_relationships(&self) -> bool {
        self.links.len() > FOCUS_LINK_THRESHOLD
    }

    pub fn table_relationship_count(&self, table: usize) -> usize {
        self.incident[table].len()
    }

    pub fn drawn_relationships(&self, focus: Option<usize>) -> impl Iterator<Item = &PlacedLink> {
        let (all, incident) = if self.focuses_relationships() {
            (
                &[][..],
                focus.map_or(&[][..], |table| self.incident[table].as_slice()),
            )
        } else {
            (self.links.as_slice(), &[][..])
        };
        all.iter().chain(incident.iter().map(|&id| &self.links[id]))
    }
}

impl Group {
    fn new(rows: &[CardRows], layers: Vec<Vec<usize>>) -> Self {
        let width = layers.len() as f32 * (TABLE_WIDTH + COLUMN_GAP) - COLUMN_GAP;
        let heights: Vec<_> = layers
            .iter()
            .map(|layer| {
                layer
                    .iter()
                    .map(|&id| rows[id].height() + ROW_GAP)
                    .sum::<f32>()
                    - ROW_GAP
            })
            .collect();
        let height = heights.iter().copied().fold(0.0, f32::max);
        Self {
            layers,
            heights,
            size: vec2(width, height),
        }
    }

    fn balance(self, rows: &[CardRows]) -> Self {
        let count = self.layers.iter().map(Vec::len).sum::<usize>();
        if count < 24 || (self.size.x <= self.size.y * 2.4 && self.size.y <= self.size.x * 1.8) {
            return self;
        }
        // Keep the traversal order but wrap wide or deep layers to avoid a long strip.
        let area = (self.heights.iter().sum::<f32>() + self.layers.len() as f32 * ROW_GAP)
            * (TABLE_WIDTH + COLUMN_GAP);
        let target_height = (area / 1.4).sqrt();
        let mut columns = Vec::new();
        let mut column = Vec::new();
        let mut height = 0.0;
        for id in self.layers.into_iter().flatten() {
            let size = rows[id].height() + ROW_GAP;
            if !column.is_empty() && height + size > target_height {
                columns.push(std::mem::take(&mut column));
                height = 0.0;
            }
            column.push(id);
            height += size;
        }
        if !column.is_empty() {
            columns.push(column);
        }
        Self::new(rows, columns)
    }
}

fn layers(root: usize, neighbors: &[Vec<usize>], seen: &mut [bool]) -> Vec<Vec<usize>> {
    let mut queue = VecDeque::from([(root, 0)]);
    let mut layers = Vec::<Vec<usize>>::new();
    seen[root] = true;
    while let Some((index, depth)) = queue.pop_front() {
        if depth == layers.len() {
            layers.push(Vec::new());
        }
        layers[depth].push(index);
        for &next in &neighbors[index] {
            if !seen[next] {
                seen[next] = true;
                queue.push_back((next, depth + 1));
            }
        }
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::diagram::{Column, Relationship, Table};

    fn arrange(catalog: &Catalog, selected: &[bool]) -> Layout {
        Layout::arrange(catalog, selected, Columns::Auto, &[])
    }

    #[test]
    fn previews_key_columns_at_low_zoom_and_expands_in_schema_order() {
        let table = Table {
            name: "ORDERS".into(),
            comment: None,
            columns: (0..10)
                .map(|index| Column {
                    primary: index == 9,
                    foreign: index == 8,
                    ..Column::default()
                })
                .collect(),
        };
        let automatic = CardRows::new(&table, Columns::Auto);
        assert_eq!(automatic.visible(1.0).columns, [0, 1, 2, 3, 4, 8, 9]);
        assert_eq!(automatic.visible(0.55).columns, [8, 9]);
        assert_eq!(automatic.visible(0.55).hidden, 8);
        assert_eq!(automatic.visible(0.30).hidden, 10);
        assert_eq!(
            CardRows::new(&table, Columns::Names).visible(1.0).hidden,
            10
        );
        assert_eq!(
            CardRows::new(&table, Columns::All).visible(1.0).columns,
            (0..10).collect::<Vec<_>>()
        );
    }

    #[test]
    fn packs_a_thousand_tables_with_a_direct_relationship_between_every_pair() {
        const TABLES: usize = 1000;
        let catalog = Catalog {
            tables: (0..TABLES)
                .map(|index| Table {
                    name: format!("T{index}"),
                    comment: None,
                    columns: Vec::new(),
                })
                .collect(),
            relationships: (0..TABLES)
                .flat_map(|child| {
                    (0..child).map(move |parent| Relationship {
                        child,
                        parent,
                        ..Default::default()
                    })
                })
                .collect(),
        };
        let mut selected = [true; TABLES];
        let layout = arrange(&catalog, &selected);
        assert_eq!(layout.relationship_count(), 499_500);
        assert_eq!(layout.drawn_relationships(None).count(), 0);
        for table in 0..TABLES {
            assert_eq!(layout.table_relationship_count(table), 999);
            assert_eq!(layout.drawn_relationships(Some(table)).count(), 999);
        }
        assert_eq!(layout.cards.iter().flatten().count(), TABLES);
        assert!(layout.size.x > layout.size.y * 0.6 && layout.size.x < layout.size.y * 2.0);
        for (index, card) in layout.cards.iter().enumerate() {
            let card = card.unwrap();
            assert!(
                !layout.cards[..index]
                    .iter()
                    .flatten()
                    .any(|other| card.intersects(*other))
            );
        }
        selected[500] = false;
        let layout = arrange(&catalog, &selected);
        assert!(layout.cards[500].is_none());
        assert_eq!(layout.table_relationship_count(500), 0);
        assert_eq!(layout.relationship_count(), 498_501);
    }

    #[test]
    fn packs_many_isolated_tables_across_the_canvas() {
        let catalog = Catalog {
            tables: (0..1000)
                .map(|index| Table {
                    name: format!("T{index}"),
                    comment: None,
                    columns: Vec::new(),
                })
                .collect(),
            relationships: Vec::new(),
        };
        let layout = arrange(&catalog, &[true; 1000]);
        assert_eq!(layout.cards.iter().flatten().count(), 1000);
        assert!(layout.size.x > layout.size.y * 0.6);
        assert!(layout.size.x < layout.size.y * 2.0);
    }

    #[test]
    fn arranges_cycles_and_isolated_tables_against_the_current_selection() {
        let catalog = Catalog {
            tables: ["A", "B", "C", "D", "E"]
                .into_iter()
                .map(|name| Table {
                    name: name.into(),
                    comment: None,
                    columns: Vec::new(),
                })
                .collect(),
            relationships: [(0, 1), (1, 2), (2, 0), (3, 3)]
                .into_iter()
                .map(|(child, parent)| Relationship {
                    child,
                    parent,
                    ..Default::default()
                })
                .collect(),
        };
        let selected = [true, false, true, true, true];
        let layout = arrange(&catalog, &selected);
        assert!(layout.cards[1].is_none());
        assert!(layout.cards[0].unwrap().right() < layout.cards[2].unwrap().left());
        let bounds = Rect::from_min_size(Pos2::ZERO, layout.size);
        for (i, card) in layout.cards.iter().enumerate() {
            if let Some(card) = card {
                assert!(bounds.contains_rect(*card));
                assert!(
                    layout.cards[..i]
                        .iter()
                        .flatten()
                        .all(|other| !card.intersects(*other))
                );
            }
        }
        assert_eq!(layout.cards, arrange(&catalog, &selected).cards);
        assert_eq!(arrange(&catalog, &[false; 5]).size, Vec2::ZERO);
    }
}
