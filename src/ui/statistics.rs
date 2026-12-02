use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, Context, Ui};

use crate::{
    oracle::{Cell, Grid},
    workspace::{StatisticPreset, StatisticsDisplay},
};

use super::App;

const CLASSIC_COUNTERS: &str = include_str!("../../assets/session-statistics.txt");

#[derive(Default)]
pub(super) struct Statistics {
    sample: Option<Grid>,
    view: Option<(StatisticsDisplay, Grid)>,
    observed: BTreeSet<String>,
}

impl Statistics {
    pub(super) fn set_sample(&mut self, sample: Grid) {
        self.observed.extend(
            sample
                .rows
                .iter()
                .filter_map(|row| name(row))
                .map(str::to_owned),
        );
        self.sample = Some(sample);
        self.view = None;
    }

    pub(super) fn clear_sample(&mut self) {
        self.sample = None;
        self.view = None;
    }

    pub(super) fn display(&mut self, settings: &StatisticsDisplay) -> Option<&Grid> {
        if self
            .view
            .as_ref()
            .is_none_or(|(current, _)| current != settings)
        {
            let sample = self.sample.as_ref()?;
            self.view = Some((settings.clone(), project(sample, settings)));
        }
        self.view.as_ref().map(|(_, grid)| grid)
    }

    fn known_counters(&self) -> impl Iterator<Item = &str> + '_ {
        self.observed.iter().map(String::as_str)
    }
}

fn name(row: &[Cell]) -> Option<&str> {
    match row.first() {
        Some(Cell::Text(text)) => Some(text),
        _ => None,
    }
}

fn project(sample: &Grid, settings: &StatisticsDisplay) -> Grid {
    let matched = |row: &&Vec<Cell>| !settings.changes_only || changed(row);
    let rows = if settings.preset == StatisticPreset::Available {
        sample.rows.iter().filter(matched).cloned().collect()
    } else {
        let available: BTreeMap<_, _> = sample
            .rows
            .iter()
            .filter_map(|row| Some((name(row)?, row)))
            .collect();
        let names: Box<dyn Iterator<Item = &str>> = match settings.preset {
            StatisticPreset::Classic => Box::new(CLASSIC_COUNTERS.lines()),
            StatisticPreset::Custom => Box::new(settings.names.iter().map(String::as_str)),
            StatisticPreset::Available => unreachable!(),
        };
        names
            .filter_map(|name| match available.get(name) {
                Some(row) if matched(row) => Some((*row).clone()),
                None if !settings.changes_only => {
                    let mut row = vec![Cell::Text(name.to_owned())];
                    row.resize(sample.columns.len(), Cell::Null);
                    Some(row)
                }
                _ => None,
            })
            .collect()
    };
    Grid {
        title: sample.title.clone(),
        columns: sample.columns.clone(),
        rows,
        more: None,
    }
}

fn changed(row: &[Cell]) -> bool {
    matches!(row.get(1), Some(Cell::Number(change)) if change != "0")
}

pub(super) struct StatisticsDialog {
    display: StatisticsDisplay,
    enabled: bool,
    counters: BTreeSet<String>,
    filter: String,
}

impl App {
    pub(super) fn open_statistics_settings(&mut self) {
        let display = self.preferences.settings.statistics_display.clone();
        let counters = CLASSIC_COUNTERS
            .lines()
            .chain(self.document().results.statistics.known_counters())
            .chain(display.names.iter().map(String::as_str))
            .map(str::to_owned)
            .collect();
        self.statistics_dialog = Some(StatisticsDialog {
            display,
            enabled: self.preferences.settings.session_statistics,
            counters,
            filter: String::new(),
        });
    }

    pub(super) fn show_statistics_settings(&mut self, context: &Context) {
        let Some(dialog) = &mut self.statistics_dialog else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("statistics-configuration")).show(context, |ui| {
                ui.heading("Session Statistics");
                ui.checkbox(&mut dialog.enabled, "Measure worksheet execution");
                ui.checkbox(&mut dialog.display.changes_only, "Show changed values only");
                ui.horizontal(|ui| {
                    ui.label("Counters");
                    ui.radio_value(
                        &mut dialog.display.preset,
                        StatisticPreset::Classic,
                        "Classic",
                    );
                    ui.radio_value(
                        &mut dialog.display.preset,
                        StatisticPreset::Available,
                        "All Available",
                    );
                    if ui
                        .radio_value(
                            &mut dialog.display.preset,
                            StatisticPreset::Custom,
                            "Custom",
                        )
                        .changed()
                        && dialog.display.names.is_empty()
                    {
                        dialog.display.names =
                            CLASSIC_COUNTERS.lines().map(str::to_owned).collect();
                    }
                });
                if dialog.display.preset == StatisticPreset::Custom {
                    dialog.counter_picker(ui);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    save = ui.button("OK").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if save {
            self.preferences.settings.session_statistics = dialog.enabled;
            self.preferences.settings.statistics_display = dialog.display.clone();
            self.statistics_dialog = None;
            self.persist_preferences();
        } else if cancel || modal.should_close() {
            self.statistics_dialog = None;
        }
    }
}

impl StatisticsDialog {
    fn counter_picker(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Find or add a counter"));
            let custom = self.filter.trim();
            if ui
                .add_enabled(
                    !custom.is_empty() && !self.counters.contains(custom),
                    egui::Button::new("Add"),
                )
                .clicked()
            {
                self.counters.insert(custom.to_owned());
                self.display.names.push(custom.to_owned());
            }
        });
        let needle = self.filter.to_lowercase();
        let matches: Vec<_> = self
            .counters
            .iter()
            .filter(|name| name.to_lowercase().contains(&needle))
            .collect();
        let count = self.display.names.len();
        ui.label(format!("{count} selected"));
        egui::ScrollArea::vertical().max_height(240.0).show_rows(
            ui,
            ui.spacing().interact_size.y,
            matches.len(),
            |ui, rows| {
                for name in &matches[rows] {
                    let mut selected = self.display.names.contains(name);
                    if ui.checkbox(&mut selected, *name).changed() {
                        if selected {
                            self.display.names.push((*name).clone());
                        } else {
                            self.display.names.retain(|item| item != *name);
                        }
                    }
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::Column;

    #[test]
    fn classic_rows_keep_order_missing_values_and_exact_numbers() {
        let sample = Grid {
            title: "Statistics".into(),
            columns: ["Statistic", "Change", "Total"]
                .into_iter()
                .map(|name| Column {
                    name: name.to_owned(),
                    data_type: String::new(),
                })
                .collect(),
            rows: vec![
                vec![
                    Cell::Text("extra".into()),
                    Cell::Number("1".into()),
                    Cell::Number("12".into()),
                ],
                vec![
                    Cell::Text("physical reads".into()),
                    Cell::Number("0".into()),
                    Cell::Number("5".into()),
                ],
                vec![
                    Cell::Text("recursive calls".into()),
                    Cell::Number("2".into()),
                    Cell::Number("9007199254740993".into()),
                ],
            ],
            more: None,
        };
        let classic = project(&sample, &StatisticsDisplay::default());
        assert_eq!(classic.rows.len(), 26);
        assert_eq!(name(&classic.rows[0]), Some("CPU used by this session"));
        assert!(matches!(&classic.rows[0][1], Cell::Null));
        assert!(matches!(&classic.rows[1][2], Cell::Number(value) if value == "9007199254740993"));
        assert_eq!(name(&classic.rows[4]), Some("physical reads"));
        let custom = StatisticsDisplay {
            preset: StatisticPreset::Custom,
            names: vec!["physical reads".into(), "extra".into()],
            changes_only: true,
        };
        let projected = project(&sample, &custom);
        assert_eq!(projected.rows.len(), 1);
        assert_eq!(name(&projected.rows[0]), Some("extra"));
    }
}
