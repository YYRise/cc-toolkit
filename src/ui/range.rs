//! Range selection in the skim lists: Ctrl-Space marks the row under the cursor as
//! the start of a range; pressed again elsewhere, it selects every row from there to
//! the cursor. Shift-Up and Shift-Down select as they move. Rows are only ever added
//! to the selection, never taken off it, and rows skim cannot select (group headers)
//! are skipped, as Tab and Ctrl-A skip them.
//!
//! skim's item list keeps the cursor's index to itself: a custom action can move the
//! cursor (`scroll_by`), select the row under it and see which row that is, nothing
//! more. So a range is selected by walking: from the cursor toward the start until the
//! start's row is under the cursor, then back, selecting each row on the way. Which
//! way to go comes from the rows' order in the input: the lists are not sorted
//! (`no_sort`), so filtering keeps that order.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use skim::binds::SkimEvent;
use skim::item::MatchedItem;
use skim::prelude::*;
use skim::tui::App;
use skim::tui::actions::ActionCallback;
use skim::tui::item_list::ItemList;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The row marked as the start of a range, by the address of its data; 0 for none.
/// Rows read it to draw the mark (`display`), so it cannot live in the closures.
/// One list is shown at a time; each `install` clears it.
static ANCHOR: AtomicUsize = AtomicUsize::new(0);

/// The mark drawn before the start's row, and its width in columns.
const MARK: &str = "◆ ";
const MARK_WIDTH: usize = 2;

/// skim's string bindings for the keys that select as they move. skim binds
/// Shift-Up and Shift-Down to scroll the preview: that moves to Alt-Up and Alt-Down.
pub const BINDS: [&str; 4] = [
    "shift-up:select+up+select",
    "shift-down:select+down+select",
    "alt-up:preview-up(1)",
    "alt-down:preview-down(1)",
];

/// The key that marks the start of a range, then selects it. Terminals send NUL for
/// Ctrl-Space; crossterm reads NUL as Ctrl and a space.
pub const RANGE_KEY: &str = "ctrl-space";

fn addr<T: ?Sized>(p: *const T) -> usize {
    p.cast::<()>() as usize
}

fn item_addr(m: &MatchedItem) -> usize {
    addr(Arc::as_ptr(&m.item))
}

/// Whether `row` is the start of a range: rows call it as they are drawn.
pub fn is_anchor<T>(row: &T) -> bool {
    let a = ANCHOR.load(Ordering::Relaxed);
    a != 0 && a == addr(row as *const T)
}

/// Draws `row` with `draw`, after the mark if it is the start of a range: the row gets
/// that much less width, so it is shortened as if the list were narrower.
pub fn display<'a, T>(
    row: &T,
    mut ctx: DisplayContext,
    color: bool,
    draw: impl FnOnce(DisplayContext) -> Line<'a>,
) -> Line<'a> {
    if !is_anchor(row) {
        return draw(ctx);
    }
    ctx.container_width = ctx.container_width.saturating_sub(MARK_WIDTH);
    let mut line = draw(ctx);
    let style = if color {
        Style::default()
            .fg(Color::Indexed(212))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    };
    line.spans.insert(0, Span::styled(MARK, style));
    line
}

/// What range selection needs of skim's item list, so the walk can be tested on a
/// plain list.
trait Cursor {
    /// The row under the cursor, `None` for one skim will not select.
    fn at(&self) -> Option<usize>;
    /// Moves the cursor `by` rows toward the end (negative: toward the start).
    fn step(&mut self, by: i32);
    /// Adds the row under the cursor to the selection, unless skim will not select it.
    fn select(&mut self);
    /// How many rows are shown.
    fn len(&self) -> usize;
}

impl Cursor for ItemList {
    fn at(&self) -> Option<usize> {
        self.selected().as_ref().map(item_addr)
    }
    fn step(&mut self, by: i32) {
        self.scroll_by(by);
    }
    fn select(&mut self) {
        if self.count() > 0 {
            ItemList::select(self);
        }
    }
    fn len(&self) -> usize {
        self.count()
    }
}

/// What Ctrl-Space does with the start of a range.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    /// Nothing marked yet: the row under the cursor (`Some`) becomes the start; on
    /// a row skim will not select, nothing happens.
    Mark(Option<usize>),
    /// The rows from the start to the cursor were selected.
    Selected,
    /// The start was not found among the rows shown: forgotten, nothing selected.
    Lost,
}

/// Ctrl-Space with `anchor` marked (0: none). `order`: each row's place in the
/// input, by address.
fn press(list: &mut impl Cursor, anchor: usize, order: &HashMap<usize, usize>) -> Press {
    if anchor == 0 {
        return Press::Mark(list.at());
    }
    if select_range(list, anchor, order) {
        Press::Selected
    } else {
        Press::Lost
    }
}

/// Selects the rows from `anchor` to the cursor, both included, and leaves the cursor
/// where it was. False, with nothing selected and the cursor in place, when `anchor`
/// is not among the rows shown.
fn select_range(list: &mut impl Cursor, anchor: usize, order: &HashMap<usize, usize>) -> bool {
    let Some(&to) = order.get(&anchor) else {
        return false;
    };
    // On a row skim will not select (a header) the cursor's place is unknown: try
    // both ways, the start is in one of them.
    let dirs: &[i32] = match list.at().and_then(|c| order.get(&c)) {
        Some(&from) if from == to => {
            list.select();
            return true;
        }
        Some(&from) if from < to => &[1],
        Some(_) => &[-1],
        None => &[1, -1],
    };
    for &dir in dirs {
        if let Some(steps) = find(list, anchor, dir) {
            // At the start now: select back to where the cursor was.
            list.select();
            for _ in 0..steps {
                list.step(-dir);
                list.select();
            }
            return true;
        }
    }
    false
}

/// Moves the cursor `dir` one row at a time until `anchor` is under it, and returns
/// how many rows that took. When `anchor` is not that way, puts the cursor back and
/// returns `None`.
fn find(list: &mut impl Cursor, anchor: usize, dir: i32) -> Option<usize> {
    let mut moved = 0;
    for _ in 0..list.len() {
        let before = list.at();
        list.step(dir);
        let now = list.at();
        // skim stops the cursor at either end of the list. No two rows it will not
        // select are next to each other, so `None` twice means it did not move.
        if now == before {
            break;
        }
        moved += 1;
        if now == Some(anchor) {
            return Some(moved);
        }
    }
    let back = i32::try_from(moved).unwrap_or(i32::MAX);
    list.step(-dir * back);
    None
}

/// Adds range selection to skim `options` built for `items`: Ctrl-Space, and typing
/// forgets the start of a range, since the rows between may no longer be the same.
/// Also clears the start left by a list shown before.
pub fn install(options: &mut SkimOptions, items: &[Arc<dyn SkimItem>]) {
    ANCHOR.store(0, Ordering::Relaxed);
    let order: HashMap<usize, usize> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (addr(Arc::as_ptr(it)), i))
        .collect();
    let key = skim::binds::parse_key(RANGE_KEY).expect("ctrl-space parses");
    let mark = ActionCallback::new_sync(move |app: &mut App| {
        let anchor = ANCHOR.load(Ordering::Relaxed);
        let next = match press(&mut app.item_list, anchor, &order) {
            Press::Mark(row) => row.unwrap_or(0),
            Press::Selected | Press::Lost => 0,
        };
        ANCHOR.store(next, Ordering::Relaxed);
        Ok(Vec::new())
    });
    options.keymap.insert(key, vec![Action::Custom(mark)]);
    let forget = ActionCallback::new_sync(|_app: &mut App| {
        ANCHOR.store(0, Ordering::Relaxed);
        Ok(Vec::new())
    });
    options
        .keymap
        .entry(SkimEvent::Change.key_event())
        .or_default()
        .push(Action::Custom(forget));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A list as skim shows it: each row an id (its address in skim), `None` for a
    /// row skim will not select. The cursor stops at either end, as skim's does.
    struct Fake {
        rows: Vec<Option<usize>>,
        cur: usize,
        sel: BTreeSet<usize>,
    }

    impl Fake {
        fn new(rows: &[Option<usize>], cur: usize) -> Self {
            Fake {
                rows: rows.to_vec(),
                cur,
                sel: BTreeSet::new(),
            }
        }
        fn selected(&self) -> Vec<usize> {
            self.sel.iter().copied().collect()
        }
    }

    impl Cursor for Fake {
        fn at(&self) -> Option<usize> {
            self.rows[self.cur]
        }
        fn step(&mut self, by: i32) {
            let max = self.rows.len() as i64 - 1;
            self.cur = (self.cur as i64 + i64::from(by)).clamp(0, max) as usize;
        }
        fn select(&mut self) {
            if let Some(id) = self.rows[self.cur] {
                self.sel.insert(id);
            }
        }
        fn len(&self) -> usize {
            self.rows.len()
        }
    }

    /// Input order of ids 1..=n, as `install` builds it from the items.
    fn order(n: usize) -> HashMap<usize, usize> {
        (1..=n).map(|id| (id, id)).collect()
    }

    #[test]
    fn selects_forward_and_keeps_the_cursor() {
        let mut l = Fake::new(&[Some(1), Some(2), Some(3), Some(4), Some(5)], 3);
        assert!(select_range(&mut l, 2, &order(5)));
        assert_eq!(l.selected(), [2, 3, 4]);
        assert_eq!(l.cur, 3);
    }

    #[test]
    fn selects_backward() {
        let mut l = Fake::new(&[Some(1), Some(2), Some(3), Some(4), Some(5)], 0);
        assert!(select_range(&mut l, 4, &order(5)));
        assert_eq!(l.selected(), [1, 2, 3, 4]);
        assert_eq!(l.cur, 0);
    }

    #[test]
    fn same_row_selects_only_it() {
        let mut l = Fake::new(&[Some(1), Some(2), Some(3)], 1);
        assert!(select_range(&mut l, 2, &order(3)));
        assert_eq!(l.selected(), [2]);
        assert_eq!(l.cur, 1);
    }

    #[test]
    fn skips_headers_and_keeps_rows_already_selected() {
        // 1 [header] 2 3 [header] 4
        let rows = [Some(1), None, Some(2), Some(3), None, Some(4)];
        let mut l = Fake::new(&rows, 5);
        l.sel.insert(9); // selected before, elsewhere
        l.sel.insert(3); // selected before, in the range
        assert!(select_range(&mut l, 1, &order(4)));
        assert_eq!(l.selected(), [1, 2, 3, 4, 9]);
        assert_eq!(l.cur, 5);
    }

    #[test]
    fn filtered_rows_are_not_selected() {
        // Rows 2 and 4 of the input are filtered out: only those shown are selected.
        let rows = [Some(1), Some(3), Some(5)];
        let mut l = Fake::new(&rows, 2);
        assert!(select_range(&mut l, 1, &order(5)));
        assert_eq!(l.selected(), [1, 3, 5]);
    }

    #[test]
    fn cursor_on_a_header_looks_both_ways() {
        let rows = [None, Some(1), Some(2), None, Some(3), Some(4)];
        let mut l = Fake::new(&rows, 3);
        assert!(select_range(&mut l, 1, &order(4)));
        assert_eq!(l.selected(), [1, 2]);
        assert_eq!(l.cur, 3);
        let mut l = Fake::new(&rows, 3);
        assert!(select_range(&mut l, 4, &order(4)));
        assert_eq!(l.selected(), [3, 4]);
        assert_eq!(l.cur, 3);
        // The cursor on the first row, a header: up is the end of the list.
        let mut l = Fake::new(&rows, 0);
        assert!(select_range(&mut l, 2, &order(4)));
        assert_eq!(l.selected(), [1, 2]);
        assert_eq!(l.cur, 0);
    }

    #[test]
    fn a_start_not_shown_selects_nothing_and_leaves_the_cursor() {
        let rows = [Some(1), Some(2), Some(4)];
        let mut l = Fake::new(&rows, 1);
        // 3 is in the input but filtered out; 7 is not in it at all.
        assert!(!select_range(&mut l, 3, &order(4)));
        assert!(!select_range(&mut l, 7, &order(4)));
        assert!(l.selected().is_empty());
        assert_eq!(l.cur, 1);
    }

    #[test]
    fn press_marks_then_selects() {
        let rows = [None, Some(1), Some(2), Some(3)];
        let ord = order(3);
        let mut l = Fake::new(&rows, 0);
        assert_eq!(
            press(&mut l, 0, &ord),
            Press::Mark(None),
            "a header is no start"
        );
        l.cur = 1;
        assert_eq!(press(&mut l, 0, &ord), Press::Mark(Some(1)));
        l.cur = 3;
        assert_eq!(press(&mut l, 1, &ord), Press::Selected);
        assert_eq!(l.selected(), [1, 2, 3]);
        assert_eq!(press(&mut l, 5, &ord), Press::Lost);
    }

    /// One test for all that touches `ANCHOR`: tests run in parallel.
    #[test]
    fn anchor_is_read_by_address_and_install_binds_and_clears_it() {
        let a = 5u8;
        let b = 6u8;
        ANCHOR.store(addr(&a as *const u8), Ordering::Relaxed);
        assert!(is_anchor(&a));
        assert!(!is_anchor(&b));

        let mut options = SkimOptionsBuilder::default()
            .bind(vec!["change:first".to_string()])
            .build()
            .unwrap();
        install(&mut options, &[]);
        // A list shown again (another mode, another sort) starts with no start.
        assert!(!is_anchor(&a));
        let key = skim::binds::parse_key(RANGE_KEY).unwrap();
        assert!(matches!(
            options.keymap.get(&key).map(Vec::as_slice),
            Some([Action::Custom(_)])
        ));
        // Typing still moves to the first match, then forgets the start.
        let change = options.keymap.get(&SkimEvent::Change.key_event()).unwrap();
        assert!(matches!(
            change.as_slice(),
            [Action::First, Action::Custom(_)]
        ));

        // Without a change binding, one is made.
        let mut options = SkimOptionsBuilder::default().build().unwrap();
        install(&mut options, &[]);
        let change = options.keymap.get(&SkimEvent::Change.key_event()).unwrap();
        assert!(matches!(change.as_slice(), [Action::Custom(_)]));
    }

    #[test]
    fn keys_parse_and_do_not_clash() {
        let mut keys: Vec<&str> = BINDS.iter().map(|b| b.split(':').next().unwrap()).collect();
        keys.push(RANGE_KEY);
        for k in &keys {
            assert!(skim::binds::parse_key(k).is_ok(), "{k}");
        }
        let unique: BTreeSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len());
        // The terminal sends NUL for Ctrl-Space, which crossterm reads as a space
        // with Ctrl.
        let k = format!("{:?}", skim::binds::parse_key(RANGE_KEY).unwrap());
        assert!(k.contains("Char(' ')") && k.contains("CONTROL"), "{k}");
    }
}
