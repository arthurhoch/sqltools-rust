use crate::oracle::{ExportOptions, LobOptions};
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum HistoryAction {
    #[default]
    Worksheet,
    Copy,
    Paste,
    Replace,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HistorySettings {
    pub enabled: bool,
    pub global: bool,
    pub action: HistoryAction,
    pub select: bool,
    pub count: usize,
    pub kilobytes: usize,
    pub distinct: bool,
    pub valid_only: bool,
}
impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            global: true,
            action: HistoryAction::Worksheet,
            select: true,
            count: 250,
            kilobytes: 8192,
            distinct: false,
            valid_only: true,
        }
    }
}
impl HistorySettings {
    pub fn push(&self, items: &mut Vec<super::HistoryItem>, item: super::HistoryItem) {
        if !self.enabled {
            return;
        }
        let mut remaining = self.kilobytes.clamp(1, 1024 * 1024) * 1024;
        if item.sql.len() + item.time.len() + item.summary.len() > remaining {
            return;
        }
        if self.distinct {
            items.retain(|i| i.sql != item.sql);
        }
        items.push(item);
        let keep = items
            .iter()
            .rev()
            .take(self.count.clamp(1, 100000))
            .take_while(|i| {
                let size = i.sql.len() + i.time.len() + i.summary.len();
                if size > remaining {
                    return false;
                }
                remaining -= size;
                true
            })
            .count();
        items.drain(..items.len() - keep);
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Face {
    #[default]
    Default,
    Verdana,
    Tahoma,
    Courier,
    Consolas,
    Segoe,
    Sans,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Appearance {
    pub face: Face,
    pub size: u8,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub foreground: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
    pub alternate: Option<[u8; 3]>,
    pub header: Option<[u8; 3]>,
    pub header_text: Option<[u8; 3]>,
    pub selected: Option<[u8; 3]>,
    pub selected_text: Option<[u8; 3]>,
    pub null: Option<[u8; 3]>,
    pub lines: Option<[u8; 3]>,
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Masks {
    pub date: String,
    pub time: String,
    pub timestamp: String,
    pub timestamp_tz: String,
    pub number: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct GridSettings {
    pub lob: LobOptions,
    pub hex_bytes: usize,
    pub show_hex: bool,
    pub max_column: usize,
    pub lines: usize,
    pub narrow: bool,
    pub remember_width: bool,
    pub wrap: bool,
    pub null: String,
    pub masks: Masks,
    pub filename: String,
    pub export: ExportOptions,
    pub history: HistorySettings,
    pub appearance: [Appearance; 5],
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            lob: Default::default(),
            hex_bytes: 32,
            show_hex: false,
            max_column: 255,
            lines: 1,
            narrow: false,
            remember_width: true,
            wrap: false,
            null: "<null>".into(),
            masks: Default::default(),
            filename: "results".into(),
            export: Default::default(),
            history: Default::default(),
            appearance: [Appearance::default(); 5],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_limits_deduplicate_and_reject_an_oversized_statement_without_eviction() {
        let opts = HistorySettings {
            count: 2,
            kilobytes: 1,
            distinct: true,
            ..Default::default()
        };
        let mut entries = Vec::new();
        for text in ["a", "b", "a", "c", &"x".repeat(1025)] {
            opts.push(
                &mut entries,
                super::super::HistoryItem {
                    sql: text.into(),
                    time: String::new(),
                    summary: String::new(),
                },
            );
        }
        assert_eq!(
            entries.iter().map(|i| i.sql.as_str()).collect::<Vec<_>>(),
            ["a", "c"]
        );
    }
}
