//! The board's geometry, paging and order. Pure: the screen asks, the app and
//! the widget answer from it.

use std::cmp::Reverse;

use super::{Task, TaskState};
use crate::core::layout::Rect;

/// The narrowest task column; below twice this the column takes the width.
const COLUMN_MIN: u16 = 24;
const COLUMN_MAX: u16 = 40;
/// The smallest tile: fewer columns or rows are used before a smaller one.
const TILE_W: u16 = 28;
const TILE_H: u16 = 6;

/// Where the parts of the board go inside the tab body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Areas {
    pub column: Rect,
    pub grid: Rect,
    pub footer: Rect,
}

/// Splits `body`: the footer is its last row, the column its left third.
pub fn areas(body: Rect) -> Areas {
    let footer = body.height.min(1);
    let height = body.height - footer;
    let column = match body.width < 2 * COLUMN_MIN {
        true => body.width,
        false => (body.width / 3).clamp(COLUMN_MIN, COLUMN_MAX),
    };
    let part = |x: u16, width: u16, y: u16, height: u16| Rect {
        x: body.x + x,
        y: body.y + y,
        width,
        height,
    };
    Areas {
        column: part(0, column, 0, height),
        grid: part(column, body.width - column, 0, height),
        footer: part(0, body.width, height, footer),
    }
}

impl Areas {
    /// How many tiles fit at once.
    pub fn per_page(&self) -> usize {
        usize::from(self.grid.width / TILE_W) * usize::from(self.grid.height / TILE_H)
    }
}

/// The page the grid shows; it stops at both ends.
#[derive(Clone, Copy, Default, Debug)]
pub struct Pager {
    page: usize,
}

impl Pager {
    /// How many pages `count` tiles take; one at least, and one when not
    /// even a tile fits.
    pub fn pages(count: usize, per_page: usize) -> usize {
        count
            .checked_div(per_page)
            .map_or(1, |_| count.div_ceil(per_page).max(1))
    }

    /// The page shown, kept inside `pages` (a resize may have cut them).
    pub fn page(&self, pages: usize) -> usize {
        self.page.min(pages.saturating_sub(1))
    }

    /// Moves one page; `false` when it is already the first or the last.
    pub fn step(&mut self, forward: bool, pages: usize) -> bool {
        let now = self.page(pages);
        let next = match forward {
            true => (now + 1).min(pages.saturating_sub(1)),
            false => now.saturating_sub(1),
        };
        self.page = next;
        next != now
    }
}

/// The tasks in column order: by state, then newest update, then id, so the
/// order never depends on redraw timing.
pub fn ordered(tasks: &[Task]) -> Vec<&Task> {
    let rank = |state: TaskState| TaskState::ALL.iter().position(|s| *s == state);
    let mut rows: Vec<&Task> = tasks.iter().collect();
    rows.sort_by_key(|t| (rank(t.state), Reverse(t.updated), t.id));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tasks::{Task, TaskId, TaskState};

    fn body(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    fn task(id: u32, state: TaskState, updated: i64) -> Task {
        let mut task = Task::new(TaskId(id), "t", 0).unwrap();
        (task.state, task.updated) = (state, updated);
        task
    }

    #[test]
    fn grid_80x24() {
        let a = areas(body(80, 24));
        assert_eq!((a.column.width, a.grid.width), (26, 54));
        assert_eq!(
            (a.column.height, a.grid.height, a.footer.height),
            (23, 23, 1)
        );
        assert_eq!(a.footer.y, 23);
        assert_eq!(a.per_page(), 3);
    }

    #[test]
    fn grid_140x30() {
        let a = areas(body(140, 30));
        assert_eq!((a.column.width, a.grid.width), (40, 100));
        assert_eq!(a.per_page(), 12);
    }

    #[test]
    fn grid_1x1_no_panic() {
        for (w, h) in [(0, 0), (1, 1), (1, 0), (0, 1), (10, 2), (47, 3)] {
            let a = areas(body(w, h));
            assert!(a.column.width + a.grid.width <= w, "{w}x{h}");
            assert!(a.column.height + a.footer.height <= h.max(a.footer.height));
            let _ = a.per_page();
        }
        assert_eq!(areas(body(1, 1)).per_page(), 0);
    }

    #[test]
    fn paging_clamps() {
        assert_eq!(Pager::pages(0, 4), 1);
        assert_eq!(Pager::pages(7, 4), 2);
        assert_eq!(Pager::pages(7, 0), 1);
        let mut pager = Pager::default();
        assert!(!pager.step(false, 2), "first page is the end");
        assert!(pager.step(true, 2));
        assert!(!pager.step(true, 2), "last page is the end");
        assert_eq!(pager.page(2), 1);
        assert_eq!(pager.page(1), 0, "fewer pages pull it back");
    }

    #[test]
    fn column_order_by_state() {
        let tasks = [
            task(1, TaskState::Todo, 5),
            task(2, TaskState::Done, 9),
            task(3, TaskState::Doing, 1),
            task(4, TaskState::Review, 1),
            task(5, TaskState::Doing, 7),
            task(6, TaskState::Doing, 7),
        ];
        let ids: Vec<u32> = ordered(&tasks).iter().map(|t| t.id.0).collect();
        assert_eq!(ids, [5, 6, 3, 4, 1, 2]);
    }
}
