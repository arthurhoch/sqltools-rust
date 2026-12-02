use std::{io, ops::Range, path::PathBuf};

use gix_imara_diff::{Algorithm, Diff, InternedInput};
use unicode_width::UnicodeWidthStr;

use crate::workspace;

pub(super) enum Input {
    Worksheet(String),
    File(PathBuf),
}

impl Input {
    fn read(self) -> io::Result<String> {
        match self {
            Self::Worksheet(text) => Ok(text),
            Self::File(path) => workspace::read_sql(&path).map(|(text, _)| text),
        }
    }
}

pub(super) struct Comparison {
    pub(super) left: Lines,
    pub(super) right: Lines,
    blocks: Vec<Block>,
    pub(super) hunks: Vec<Range<usize>>,
    pub(super) row_count: usize,
}

pub(super) struct Lines {
    text: String,
    starts: Vec<usize>,
    pub(super) widest: usize,
}

impl Lines {
    fn new(text: String) -> Self {
        let (text, _) = workspace::prepare_editor_text(text);
        let mut starts = Vec::new();
        let mut offset = 0;
        let mut widest = 0;
        for line in text.split_inclusive('\n') {
            starts.push(offset);
            offset += line.len();
            let (content, _) = Self::split_ending(line);
            let width = content.width() + content.bytes().filter(|&byte| byte == b'\t').count() * 4;
            widest = widest.max(width);
        }
        starts.push(offset);
        Self {
            text,
            starts,
            widest,
        }
    }

    fn split_ending(line: &str) -> (&str, bool) {
        match line.strip_suffix('\n') {
            Some(line) => (line.strip_suffix('\r').unwrap_or(line), true),
            None => (line, false),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub(super) fn get(&self, index: usize) -> (&str, bool) {
        let line = &self.text[self.starts[index]..self.starts[index + 1]];
        Self::split_ending(line)
    }

    pub(super) fn has_final_newline(&self) -> bool {
        self.text.ends_with('\n')
    }

    fn tokens(&self) -> impl Iterator<Item = (&str, bool)> {
        (0..self.len()).map(|index| self.get(index))
    }
}

struct Block {
    rows: Range<usize>,
    left: Range<usize>,
    right: Range<usize>,
    changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) left: Option<usize>,
    pub(super) right: Option<usize>,
    pub(super) changed: bool,
}

impl Comparison {
    pub(super) fn read(left: String, right: Input) -> io::Result<Self> {
        Ok(Self::new(left, right.read()?))
    }

    fn new(left: String, right: String) -> Self {
        let left = Lines::new(left);
        let right = Lines::new(right);
        let mut input = InternedInput::default();
        input.update_before(left.tokens());
        input.update_after(right.tokens());
        let mut diff = Diff::compute(Algorithm::Histogram, &input);
        diff.postprocess_no_heuristic(&input);

        let mut comparison = Self {
            left,
            right,
            blocks: Vec::new(),
            hunks: Vec::new(),
            row_count: 0,
        };
        let (mut left_end, mut right_end) = (0, 0);
        for hunk in diff.hunks() {
            let (left, right) = (
                hunk.before.start as usize..hunk.before.end as usize,
                hunk.after.start as usize..hunk.after.end as usize,
            );
            comparison.push(left_end..left.start, right_end..right.start, false);
            (left_end, right_end) = (left.end, right.end);
            comparison.push(left, right, true);
        }
        comparison.push(
            left_end..comparison.left.len(),
            right_end..comparison.right.len(),
            false,
        );
        comparison
    }

    fn push(&mut self, left: Range<usize>, right: Range<usize>, changed: bool) {
        let count = left.len().max(right.len());
        if count == 0 {
            return;
        }
        let rows = self.row_count..self.row_count + count;
        self.row_count = rows.end;
        if changed {
            self.hunks.push(rows.clone());
        }
        self.blocks.push(Block {
            rows,
            left,
            right,
            changed,
        });
    }

    pub(super) fn row(&self, index: usize) -> Row {
        let block = &self.blocks[self.blocks.partition_point(|block| block.rows.end <= index)];
        let offset = index - block.rows.start;
        let left = block.left.start + offset;
        let right = block.right.start + offset;
        Row {
            left: block.left.contains(&left).then_some(left),
            right: block.right.contains(&right).then_some(right),
            changed: block.changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_and_insertions_align_the_following_unchanged_lines() {
        let comparison = Comparison::new(
            "SELECT 'ação';\nold\nUPDATE customers;\nCOMMIT;\nremoved\n".into(),
            "SELECT 'ação';\nnew\nextra\nUPDATE customers;\nCOMMIT;\n".into(),
        );
        assert_eq!(comparison.hunks, [1..3, 5..6]);
        let lines: Vec<_> = (0..comparison.row_count)
            .map(|index| {
                let row = comparison.row(index);
                (
                    row.left.map(|line| comparison.left.get(line).0),
                    row.right.map(|line| comparison.right.get(line).0),
                    row.changed,
                )
            })
            .collect();
        assert_eq!(
            lines,
            [
                (Some("SELECT 'ação';"), Some("SELECT 'ação';"), false),
                (Some("old"), Some("new"), true),
                (None, Some("extra"), true),
                (Some("UPDATE customers;"), Some("UPDATE customers;"), false),
                (Some("COMMIT;"), Some("COMMIT;"), false),
                (Some("removed"), None, true)
            ]
        );
    }

    #[test]
    fn line_endings_normalize_but_missing_final_newline_and_content_spaces_are_changes() {
        let a = "a\r\nb \r\nc\r\n".to_owned();
        let b = "a\nb \nc\n".to_owned();
        assert!(Comparison::new(a.clone(), b).hunks.is_empty());
        assert!(
            Comparison::new(a.clone(), "a\rb \rc\r".into())
                .hunks
                .is_empty()
        );
        let changed = Comparison::new(a, "a\nb\nc".into());
        assert_eq!(changed.hunks.as_slice(), std::slice::from_ref(&(1..3)));
        assert!(changed.left.has_final_newline());
        assert!(!changed.right.has_final_newline());
        let empty = Comparison::new(String::new(), String::new());
        assert_eq!(empty.row_count, 0);
        let blank = Comparison::new(String::new(), "\n".into());
        assert!(blank.row(0).left.is_none());
        assert_eq!(blank.right.get(0), ("", true));
    }

    #[test]
    fn file_target_uses_the_worksheet_decoder_and_propagates_io_errors() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.sql");
        std::fs::write(&path, [b'-', b'-', b' ', 0xe9, b'\n']).unwrap();
        let comparison = Comparison::read("-- é\n".into(), Input::File(path)).unwrap();
        assert!(comparison.hunks.is_empty());
        let missing = Input::File(directory.path().join("absent.sql"));
        assert_eq!(
            Comparison::read(String::new(), missing)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn long_equal_spans_keep_random_access_without_allocating_rows() {
        let unchanged = "select 1;\n".repeat(100_000);
        let comparison = Comparison::new(unchanged.clone(), format!("{unchanged}commit;\n"));
        assert_eq!(comparison.row_count, 100_001);
        assert_eq!(comparison.blocks.len(), 2);
        assert_eq!(comparison.row(80_000).left, Some(80_000));
        assert_eq!(comparison.row(100_000).right, Some(100_000));
    }
}
