use super::{Columns, GridState, Rect};

#[derive(Clone, Copy)]
pub(in crate::ui::panels) enum RecordMove {
    Home,
    PageUp,
    Previous,
    Next,
    PageDown,
    End,
}

// Page commands stop at the visible edge first, then advance a full page.
// In a rotated grid the record axis consists of variable-width columns.
#[derive(Clone, Copy, Default)]
pub(super) struct Page {
    first: usize,
    last: usize,
}

impl Page {
    fn from_bounds(first: usize, end: usize) -> Self {
        Self {
            first,
            last: end.saturating_sub(1).max(first),
        }
    }

    pub(super) fn rows(viewport: Rect, row_height: f32, header_height: f32) -> Self {
        Self::from_bounds(
            (viewport.top() / row_height).ceil() as usize,
            ((viewport.bottom() - header_height) / row_height).floor() as usize,
        )
    }

    pub(super) fn columns(viewport: Rect, gutter: f32, columns: &Columns) -> Self {
        let first = columns.edges.partition_point(|&x| x < viewport.left());
        let end = columns
            .edges
            .partition_point(|&x| x <= viewport.right() - gutter);
        Self::from_bounds(first, end.saturating_sub(1))
    }

    pub(super) fn target(self, action: RecordMove, current: usize, count: usize) -> usize {
        let size = self.last - self.first + 1;
        let last = count.saturating_sub(1);
        match action {
            RecordMove::Home => 0,
            RecordMove::PageUp if current > self.first => self.first,
            RecordMove::PageUp => current.saturating_sub(size),
            RecordMove::Previous => current.saturating_sub(1),
            RecordMove::Next => current + 1,
            RecordMove::PageDown if current < self.last => self.last,
            RecordMove::PageDown => current + size,
            RecordMove::End => last,
        }
        .min(last)
    }
}

impl GridState {
    pub(in crate::ui::panels) fn current_record(&self, pivot: bool) -> usize {
        self.selection.focus.record(pivot)
    }

    pub(in crate::ui::panels) fn move_record(
        &mut self,
        action: RecordMove,
        pivot: bool,
        count: usize,
    ) {
        if count == 0 {
            return;
        }
        let mut point = self.selection.focus;
        let target = self.record_page.target(action, point.record(pivot), count);
        point.set_record(pivot, target);
        self.selection.select(point, false);
        self.selection_explicit = true;
        self.reveal_focus = true;
    }

    pub(in crate::ui::panels) fn rotate(&mut self) {
        let mut selection = std::mem::take(&mut self.selection);
        let explicit = self.selection_explicit;
        selection.transpose();
        self.reset_orientation();
        self.selection = selection;
        self.selection_explicit = explicit;
        self.reveal_focus = true;
    }
}
