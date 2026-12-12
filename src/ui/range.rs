//! Range selection in the skim lists: Ctrl-L marks the row under the cursor as
//! the start of a range; pressed again elsewhere, it selects every row from there to
//! the cursor; it only ever adds rows to the selection. Shift-Up and Shift-Down select
//! from the row they were first pressed on to the cursor, as file managers do: going
//! back takes rows off again, going past that row selects on its other side. They
//! only take off rows they selected themselves. Rows skim cannot select (group
//! headers) are skipped, as Tab and Ctrl-A skip them.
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
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The row marked as the start of a range, by the address of its data; 0 for none.
/// Rows read it to draw the mark (`display`), so it cannot live in the closures.
/// One list is shown at a time; each `install` clears it.
static ANCHOR: AtomicUsize = AtomicUsize::new(0);

/// The mark drawn before the start's row, and its width in columns.
const MARK: &str = "◆ ";
const MARK_WIDTH: usize = 2;

/// skim's string bindings that go with range selection. skim binds Shift-Up and
/// Shift-Down to scroll the preview: that moves to Alt-Up and Alt-Down, and
/// `install` binds Shift-Up and Shift-Down (`SHIFT_KEYS`) to select.
pub const BINDS: [&str; 2] = ["alt-up:preview-up(1)", "alt-down:preview-down(1)"];

/// The keys that select from where they were first pressed to the cursor: up, down.
pub const SHIFT_KEYS: [&str; 2] = ["shift-up", "shift-down"];

/// Whether `a` changes the selection its own way (Tab, Shift-Tab, Ctrl-A), after
/// which Shift-Up and Shift-Down start again from the cursor.
fn selects(a: &Action) -> bool {
    matches!(
        a,
        Action::Toggle
            | Action::ToggleIn
            | Action::ToggleOut
            | Action::ToggleAll
            | Action::Select
            | Action::SelectAll
            | Action::SelectRow(_)
            | Action::DeselectAll
    )
}

/// The key that marks the start of a range, then selects it. Not Ctrl-Space: macOS
/// takes that to switch input sources by default, and the list never sees it. skim
/// has Ctrl-L redraw the screen, which a full-screen list does not need.
pub const RANGE_KEY: &str = "ctrl-l";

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

/// What Shift-Up and Shift-Down need besides: to see and undo a selection.
trait Selecting: Cursor {
    /// Whether the row under the cursor is selected.
    fn is_selected(&mut self) -> bool;
    /// Takes the row under the cursor off the selection; only called when it is on.
    fn unselect(&mut self);
}

impl Cursor for App {
    fn at(&self) -> Option<usize> {
        Cursor::at(&self.item_list)
    }
    fn step(&mut self, by: i32) {
        Cursor::step(&mut self.item_list, by);
    }
    fn select(&mut self) {
        Cursor::select(&mut self.item_list);
    }
    fn len(&self) -> usize {
        Cursor::len(&self.item_list)
    }
}

/// skim tells the selection only through `App::results`: the selected rows, or the
/// row under the cursor when none is selected.
impl Selecting for App {
    fn is_selected(&mut self) -> bool {
        let Some(x) = Cursor::at(self) else {
            return false;
        };
        let results: Vec<usize> = self.results().iter().map(item_addr).collect();
        if results != [x] {
            return results.contains(&x);
        }
        // Nothing selected, or only this row. Toggle another row and look again:
        // from nothing, that row alone; from this row, both.
        // Toggling this row or a header tells nothing: the results stay [x].
        for i in 0..self.item_list.count() {
            self.item_list.toggle_at(i);
            let probe: Vec<usize> = self.results().iter().map(item_addr).collect();
            self.item_list.toggle_at(i);
            if probe != [x] {
                return probe.len() > 1;
            }
        }
        // No other row skim will select: go by the count it drew.
        self.input
            .status_info
            .as_ref()
            .is_some_and(|s| s.selected > 0)
    }
    fn unselect(&mut self) {
        self.item_list.toggle();
    }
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

/// What Ctrl-L does with the start of a range.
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

/// Ctrl-L with `anchor` marked (0: none). `order`: each row's place in the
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

/// A run of Shift-Up and Shift-Down presses: where it started, where it left the
/// cursor, and the rows it selected itself (the only ones it may take off again).
#[derive(Debug)]
struct Round {
    start: usize,
    at: usize,
    ours: HashSet<usize>,
}

/// Shift-Up (`dir` -1) or Shift-Down (1): moves the cursor one row, skipping rows skim
/// will not select, so that the rows from the round's start to the cursor are
/// selected. A round goes on while the cursor is where its last press left it;
/// otherwise (another key moved it) a new one starts at the cursor, or, on a header,
/// at the row the cursor moves to.
fn shift(
    list: &mut impl Selecting,
    dir: i32,
    round: &mut Option<Round>,
    order: &HashMap<usize, usize>,
) {
    let cur = list.at();
    if round.as_ref().is_some_and(|r| Some(r.at) != cur) {
        *round = None;
    }
    let r = match round {
        Some(r) => r,
        None => {
            let start = match cur {
                Some(c) => c,
                None => {
                    if !move_to_row(list, dir) {
                        return;
                    }
                    list.at().expect("moved onto a row")
                }
            };
            let mut ours = HashSet::new();
            if !list.is_selected() {
                list.select();
                ours.insert(start);
            }
            let r = round.insert(Round {
                start,
                at: start,
                ours,
            });
            if cur.is_none() {
                // The press that found the start has done its move.
                return;
            }
            r
        }
    };
    let (Some(&here), Some(&start)) = (order.get(&r.at), order.get(&r.start)) else {
        *round = None;
        return;
    };
    let back = (dir < 0 && here > start) || (dir > 0 && here < start);
    if back {
        // The row under the cursor leaves the range: off with it if this round put it
        // on. The start is that way, so there is a row to move to.
        if r.ours.remove(&r.at) && list.is_selected() {
            list.unselect();
        }
        move_to_row(list, dir);
    } else if move_to_row(list, dir) {
        let Some(row) = list.at() else { return };
        if !list.is_selected() {
            list.select();
            r.ours.insert(row);
        }
    }
    if let Some(at) = list.at() {
        r.at = at;
    }
}

/// Moves the cursor `dir` to the next row skim will select. False, with the cursor
/// where it was, when there is none that way.
fn move_to_row(list: &mut impl Cursor, dir: i32) -> bool {
    let mut moved = 0;
    loop {
        let before = list.at();
        list.step(dir);
        let now = list.at();
        // skim stops the cursor at either end; no two headers are next to each other.
        if now == before {
            break;
        }
        moved += 1;
        if now.is_some() {
            return true;
        }
    }
    list.step(-dir * moved);
    false
}

/// Adds range selection to skim `options` built for `items`: Ctrl-L, Shift-Up and
/// Shift-Down. Typing forgets the start of a range, since the rows between may no
/// longer be the same; Ctrl-L, and keys that select their own way (Tab, Shift-Tab,
/// Ctrl-A), end a Shift round. Also
/// clears the start left by a list shown before.
pub fn install(options: &mut SkimOptions, items: &[Arc<dyn SkimItem>]) {
    ANCHOR.store(0, Ordering::Relaxed);
    let order: Arc<HashMap<usize, usize>> = Arc::new(
        items
            .iter()
            .enumerate()
            .map(|(i, it)| (addr(Arc::as_ptr(it)), i))
            .collect(),
    );
    let round: Arc<Mutex<Option<Round>>> = Arc::default();
    let end_round = {
        let round = Arc::clone(&round);
        move || *round.lock().unwrap_or_else(|e| e.into_inner()) = None
    };

    let key = skim::binds::parse_key(RANGE_KEY).expect("the range key parses");
    let mark = {
        let (order, end_round) = (Arc::clone(&order), end_round.clone());
        ActionCallback::new_sync(move |app: &mut App| {
            end_round();
            let anchor = ANCHOR.load(Ordering::Relaxed);
            let next = match press(&mut app.item_list, anchor, &order) {
                Press::Mark(row) => row.unwrap_or(0),
                Press::Selected | Press::Lost => 0,
            };
            ANCHOR.store(next, Ordering::Relaxed);
            Ok(Vec::new())
        })
    };
    options.keymap.insert(key, vec![Action::Custom(mark)]);

    for (name, dir) in SHIFT_KEYS.into_iter().zip([-1, 1]) {
        let (order, round) = (Arc::clone(&order), Arc::clone(&round));
        let go = ActionCallback::new_sync(move |app: &mut App| {
            let mut round = round.lock().unwrap_or_else(|e| e.into_inner());
            shift(app, dir, &mut round, &order);
            // skim refreshes the preview after its own moves, not after a custom
            // action's: without this the preview keeps the row the cursor left.
            Ok(vec![Event::RunPreview])
        });
        let key = skim::binds::parse_key(name).expect("shift keys parse");
        options.keymap.insert(key, vec![Action::Custom(go)]);
    }
    for acts in options.keymap.values_mut() {
        if acts.iter().any(selects) {
            let end_round = end_round.clone();
            let end = ActionCallback::new_sync(move |_app: &mut App| {
                end_round();
                Ok(Vec::new())
            });
            acts.insert(0, Action::Custom(end));
        }
    }

    let forget = ActionCallback::new_sync(move |_app: &mut App| {
        ANCHOR.store(0, Ordering::Relaxed);
        end_round();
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

    impl Selecting for Fake {
        fn is_selected(&mut self) -> bool {
            self.rows[self.cur].is_some_and(|id| self.sel.contains(&id))
        }
        fn unselect(&mut self) {
            let id = self.rows[self.cur].expect("unselect on a row");
            assert!(self.sel.remove(&id), "unselect of a row not selected");
        }
    }

    /// Presses Shift-Up (`-1`) or Shift-Down (`1`) on `l` for each of `dirs`.
    fn shifts(l: &mut Fake, round: &mut Option<Round>, ord: &HashMap<usize, usize>, dirs: &[i32]) {
        for &d in dirs {
            shift(l, d, round, ord);
        }
    }

    #[test]
    fn shift_grows_shrinks_and_crosses_the_start() {
        let ord = order(6);
        let rows: Vec<_> = (1..=6).map(Some).collect();
        let mut l = Fake::new(&rows, 1); // on 2
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1, 1, 1]);
        assert_eq!(l.selected(), [2, 3, 4, 5]);
        assert_eq!(l.cur, 4);
        shifts(&mut l, &mut r, &ord, &[-1, -1]);
        assert_eq!(l.selected(), [2, 3]);
        assert_eq!(l.cur, 2);
        // Back to the start, then past it: the other side.
        shifts(&mut l, &mut r, &ord, &[-1, -1]);
        assert_eq!(l.selected(), [1, 2]);
        assert_eq!(l.cur, 0);
        shifts(&mut l, &mut r, &ord, &[1]);
        assert_eq!(l.selected(), [2]);
        assert_eq!(l.cur, 1);
    }

    #[test]
    fn shift_skips_headers() {
        // [header] 1 2 [header] 3 4
        let rows = [None, Some(1), Some(2), None, Some(3), Some(4)];
        let ord = order(4);
        let mut l = Fake::new(&rows, 2); // on 2
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1]);
        assert_eq!(l.selected(), [2, 3]);
        assert_eq!(l.cur, 4, "over the header");
        shifts(&mut l, &mut r, &ord, &[-1]);
        assert_eq!(l.selected(), [2]);
        assert_eq!(l.cur, 2);
        // Starting on a header: the first press moves to a row and starts there.
        let mut l = Fake::new(&rows, 3);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1]);
        assert_eq!(l.selected(), [3]);
        assert_eq!(l.cur, 4);
        shifts(&mut l, &mut r, &ord, &[1]);
        assert_eq!(l.selected(), [3, 4]);
    }

    #[test]
    fn shift_keeps_rows_it_did_not_select() {
        let ord = order(5);
        let rows: Vec<_> = (1..=5).map(Some).collect();
        let mut l = Fake::new(&rows, 0); // on 1
        l.sel.insert(3); // selected before, with Tab say
        l.sel.insert(9); // and one filtered out
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1, 1, 1]);
        assert_eq!(l.selected(), [1, 2, 3, 4, 9]);
        shifts(&mut l, &mut r, &ord, &[-1, -1, -1]);
        assert_eq!(l.selected(), [1, 3, 9]);
        // The start, selected before the round, stays too.
        let mut l = Fake::new(&rows, 2); // on 3, selected
        l.sel.insert(3);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1, -1, -1, 1]);
        assert_eq!(l.selected(), [3]);
    }

    #[test]
    fn shift_starts_again_where_another_key_left_the_cursor() {
        let ord = order(6);
        let rows: Vec<_> = (1..=6).map(Some).collect();
        let mut l = Fake::new(&rows, 0);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1]); // 1, 2
        l.cur = 4; // Down, Down, Down
        shifts(&mut l, &mut r, &ord, &[-1]); // a new round from 5
        assert_eq!(l.selected(), [1, 2, 4, 5]);
        // Going back over 5 again takes off only this round's rows.
        shifts(&mut l, &mut r, &ord, &[1, 1]);
        assert_eq!(l.selected(), [1, 2, 5, 6]);
        assert_eq!(r.as_ref().map(|r| r.start), Some(5));
    }

    #[test]
    fn shift_starts_again_after_typing() {
        // Typing ends the round (`install` clears it on a change): then the list may
        // be another, and the round starts on the cursor.
        let ord = order(6);
        let mut l = Fake::new(&[Some(1), Some(2), Some(3)], 0);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1]);
        assert_eq!(l.selected(), [1, 2]);
        r = None; // a change
        l.rows = vec![Some(4), Some(5), Some(6)];
        l.cur = 1;
        shifts(&mut l, &mut r, &ord, &[-1, 1]);
        assert_eq!(l.selected(), [1, 2, 5]);
        // The start filtered out under a kept round: it ends, nothing changes.
        let mut r = Some(Round {
            start: 7,
            at: 5,
            ours: HashSet::new(),
        });
        shifts(&mut l, &mut r, &ord, &[1]);
        assert!(r.is_none());
        assert_eq!(l.cur, 1);
    }

    #[test]
    fn shift_stops_at_either_end() {
        let ord = order(3);
        let rows = [None, Some(1), Some(2), Some(3), None];
        let mut l = Fake::new(&rows, 1);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[-1, -1]);
        assert_eq!(l.selected(), [1]);
        assert_eq!(l.cur, 1, "no row above, only a header");
        shifts(&mut l, &mut r, &ord, &[1, 1, 1, 1]);
        assert_eq!(l.selected(), [1, 2, 3]);
        assert_eq!(l.cur, 3);
        // On a header at the end with nothing that way: nothing happens.
        let mut l = Fake::new(&rows, 4);
        let mut r = None;
        shifts(&mut l, &mut r, &ord, &[1]);
        assert!(l.selected().is_empty() && r.is_none());
        assert_eq!(l.cur, 4);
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
            .bind(vec![
                "change:first".to_string(),
                "ctrl-a:toggle-all".to_string(),
            ])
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

        // Shift-Up and Shift-Down are custom actions; Tab, Shift-Tab and Ctrl-A first
        // end a Shift round, then do what they did.
        for k in SHIFT_KEYS {
            let k = skim::binds::parse_key(k).unwrap();
            assert!(matches!(
                options.keymap.get(&k).map(Vec::as_slice),
                Some([Action::Custom(_)])
            ));
        }
        let tab = options.keymap.get(&skim::binds::parse_key("tab").unwrap());
        assert!(matches!(
            tab.map(Vec::as_slice),
            Some([Action::Custom(_), Action::Toggle, Action::Down(1)])
        ));
        let ctrl_a = options
            .keymap
            .get(&skim::binds::parse_key("ctrl-a").unwrap());
        assert!(matches!(
            ctrl_a.map(Vec::as_slice),
            Some([Action::Custom(_), Action::ToggleAll])
        ));
        // Every key that selects its own way (Shift-Tab has several spellings).
        for acts in options.keymap.values() {
            if acts.iter().any(selects) {
                assert!(matches!(acts.first(), Some(Action::Custom(_))), "{acts:?}");
            }
        }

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
        keys.extend(SHIFT_KEYS);
        for k in &keys {
            assert!(skim::binds::parse_key(k).is_ok(), "{k}");
        }
        let unique: BTreeSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len());
        let k = format!("{:?}", skim::binds::parse_key(RANGE_KEY).unwrap());
        assert!(k.contains("Char('l')") && k.contains("CONTROL"), "{k}");
    }
}
