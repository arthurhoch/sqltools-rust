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
    pub(super) show_text: bool,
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
            show_text: false,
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

    pub(super) fn show(&mut self, ui: &mut Ui) {
        let Some(selected) = self.nodes.get(self.selected) else {
            ui.label("Oracle returned an empty plan.");
            return;
        };
        bar_frame(ui, 6, 3).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Expand All").clicked() {
                    self.collapsed.clear();
                }
                if ui.small_button("Collapse All").clicked() {
                    self.collapsed = self.children.keys().copied().collect();
                }
                if self.truncated {
                    ui.label("Plan step limit reached.");
                }
            });
        });
        egui::Panel::right("plan-properties")
            .default_size(235.0)
            .size_range(150.0..=(ui.available_width() * 0.62).max(150.0))
            .resizable(true)
            .show(ui, |ui| properties(ui, selected));
        let visible = self.visible();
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
                                        self.collapsed.insert(node.id);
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
    }
}

fn properties(ui: &mut Ui, node: &PlanNode) {
    ui.label(RichText::new(format!("Step {}", node.id)).strong());
    ui.separator();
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
        for (label, value) in [
            ("Access Predicates", node.access_predicates.as_deref()),
            ("Filter Predicates", node.filter_predicates.as_deref()),
        ] {
            if let Some(value) = value {
                ui.separator();
                ui.label(RichText::new(label).strong());
                ui.add(egui::Label::new(RichText::new(value).monospace()).selectable(true));
            }
        }
    });
}
