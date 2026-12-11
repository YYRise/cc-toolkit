//! Enter in the session list: with rows selected it deletes them (after the same
//! list and question as Ctrl-X); with none it resumes the highlighted session.
//!
//! skim keeps its selection to itself, and what it reports cannot tell "nothing
//! selected" from "only the highlighted row selected": either way `App::results`
//! gives the highlighted row. So Enter runs a custom action that asks the list,
//! then closes skim as Enter (`accept`) or as the delete key (`accept(<PICKED>)`).

use skim::item::MatchedItem;
use skim::prelude::*;
use skim::tui::App;
use skim::tui::actions::ActionCallback;

/// What Enter closes skim with when rows are selected: `accept(<PICKED>)`. Not a key
/// name, so no key can send it.
pub const PICKED: &str = "enter-picked";

fn item_addr(m: &MatchedItem) -> usize {
    Arc::as_ptr(&m.item).cast::<()>() as usize
}

/// What the check needs of skim, so it can be tested on a plain list.
trait Selection {
    /// skim's results: the selection, or the highlighted row when none (none on a
    /// header). By address.
    fn results(&mut self) -> Vec<usize>;
    /// The highlighted row, `None` on a row skim will not select.
    fn current(&self) -> Option<usize>;
    /// How many rows are shown.
    fn count(&self) -> usize;
    /// Selects row `i`, or unselects it if selected; rows skim will not select stay
    /// as they are.
    fn toggle_at(&mut self, i: usize);
    /// The count skim last drew next to the matches.
    fn drawn_count(&self) -> Option<usize>;
}

impl Selection for App {
    fn results(&mut self) -> Vec<usize> {
        App::results(self).iter().map(item_addr).collect()
    }
    fn current(&self) -> Option<usize> {
        self.item_list.selected().as_ref().map(item_addr)
    }
    fn count(&self) -> usize {
        self.item_list.count()
    }
    fn toggle_at(&mut self, i: usize) {
        self.item_list.toggle_at(i);
    }
    fn drawn_count(&self) -> Option<usize> {
        self.input.status_info.as_ref().map(|s| s.selected)
    }
}

/// Whether any row is selected. Leaves the selection as it found it.
fn any_selected(list: &mut impl Selection) -> bool {
    let first = list.results();
    let x = match first.as_slice() {
        [] => return false, // nothing selected, the cursor on a header
        [x] => *x,
        _ => return true,
    };
    if list.current() != Some(x) {
        return true; // one row selected, not the highlighted one
    }
    // Nothing selected, or only the highlighted row. Toggle another row and look
    // again: from nothing, that row alone; from the highlighted row, both. Toggling
    // the highlighted row or a header tells nothing (the results stay [x]).
    for i in 0..list.count() {
        list.toggle_at(i);
        let probe = list.results();
        list.toggle_at(i);
        if probe != [x] {
            return probe.len() > 1;
        }
    }
    // No other row skim will select: go by the count it drew.
    list.drawn_count().unwrap_or(0) > 0
}

/// Binds Enter in skim `options`: delete the selected rows, or resume when none are.
pub fn install(options: &mut SkimOptions) {
    let key = skim::binds::parse_key("enter").expect("enter parses");
    let enter = ActionCallback::new_sync(|app: &mut App| {
        let picked = any_selected(app).then(|| PICKED.to_string());
        Ok(vec![Event::Action(Action::Accept(picked))])
    });
    options.keymap.insert(key, vec![Action::Custom(enter)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list as skim keeps it: rows by id (`None` for a header), the cursor, and the
    /// selection in the order rows were added.
    struct Fake {
        rows: Vec<Option<usize>>,
        cur: usize,
        sel: Vec<usize>,
        drawn: Option<usize>,
    }

    impl Fake {
        fn new(rows: &[Option<usize>], cur: usize, sel: &[usize]) -> Self {
            Fake {
                rows: rows.to_vec(),
                cur,
                sel: sel.to_vec(),
                drawn: Some(sel.len()),
            }
        }
    }

    impl Selection for Fake {
        fn results(&mut self) -> Vec<usize> {
            if self.sel.is_empty() {
                self.current().into_iter().collect()
            } else {
                self.sel.clone()
            }
        }
        fn current(&self) -> Option<usize> {
            self.rows[self.cur]
        }
        fn count(&self) -> usize {
            self.rows.len()
        }
        fn toggle_at(&mut self, i: usize) {
            let Some(id) = self.rows[i] else { return };
            match self.sel.iter().position(|&s| s == id) {
                Some(p) => {
                    self.sel.remove(p);
                }
                None => self.sel.push(id),
            }
        }
        fn drawn_count(&self) -> Option<usize> {
            self.drawn
        }
    }

    const ROWS: [Option<usize>; 5] = [None, Some(1), Some(2), None, Some(3)];

    fn check(cur: usize, sel: &[usize]) -> bool {
        let mut f = Fake::new(&ROWS, cur, sel);
        let got = any_selected(&mut f);
        assert_eq!(f.sel, sel, "the selection is left as it was");
        got
    }

    #[test]
    fn nothing_selected() {
        for cur in 0..ROWS.len() {
            assert!(!check(cur, &[]), "cursor on row {cur}");
        }
    }

    #[test]
    fn only_the_highlighted_row_selected() {
        // The case skim's results cannot tell from nothing selected.
        assert!(check(1, &[1]));
        assert!(check(2, &[2]));
        assert!(check(4, &[3]));
    }

    #[test]
    fn other_rows_selected() {
        assert!(check(1, &[2]));
        assert!(check(0, &[3])); // the cursor on a header
        assert!(check(2, &[1, 3]));
        assert!(check(1, &[1, 2, 3]));
    }

    #[test]
    fn one_row_only_goes_by_the_drawn_count() {
        let rows = [None, Some(7)];
        let mut f = Fake::new(&rows, 1, &[7]);
        assert!(any_selected(&mut f));
        assert_eq!(f.sel, [7]);
        let mut f = Fake::new(&rows, 1, &[]);
        assert!(!any_selected(&mut f));
        f.drawn = None;
        assert!(!any_selected(&mut f));
    }

    #[test]
    fn picked_is_not_a_key() {
        assert!(skim::binds::parse_key(PICKED).is_err());
    }
}
