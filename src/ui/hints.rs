//! The key hints atop a list, laid out to the width skim gives its header.
//!
//! With the preview pane on the right the header gets about half the terminal, and
//! skim cuts off what does not fit: a hint line ended in half an entry ("Ctrl").
//! So when a hint line does not fit, the entries are packed again to the width
//! (entries are separated by two spaces and never split), and laid out again whenever the
//! highlighted row changes: after the terminal is resized, the next cursor move
//! fixes the header.

use crate::text::str_width;
use ratatui::layout::Rect;
use skim::prelude::*;
use skim::tui::actions::ActionCallback;
use skim::tui::{App, Event};

/// What separates two entries on a hint line.
const GAP: &str = "  ";

/// `keys` (lines of entries) laid out to `width` columns. When every line fits,
/// the lines stay as they are: keys acting on the highlighted session, then the
/// rest. When one does not, that grouping is given up for fewer lines: all the
/// entries are packed in order, as many to a line as fit, which leaves the list one
/// row more in a narrow pane. An entry wider than `width` keeps a line of its own;
/// a `width` of 0 leaves `keys` as it is.
pub fn lay_out(keys: &str, width: usize) -> String {
    if width == 0 || keys.split('\n').all(|line| str_width(line) <= width) {
        return keys.to_string();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for entry in keys
        .split('\n')
        .flat_map(|line| line.split(GAP))
        .filter(|e| !e.is_empty())
    {
        if cur.is_empty() {
            cur = entry.to_string();
        } else if str_width(&cur) + GAP.len() + str_width(entry) <= width {
            cur.push_str(GAP);
            cur.push_str(entry);
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = entry.to_string();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines.join("\n")
}

/// Lays out the header of `options` to fit: now, by the terminal's size, and again
/// on skim's `start` and `focus` events, by the header's area. `header` builds the
/// whole header from the laid-out `keys`.
pub fn install<F>(options: &mut SkimOptions, keys: &'static str, header: F)
where
    F: Fn(&str) -> String + Send + Sync + 'static,
{
    // skim pads the header on the left by the width of its two row markers.
    let indent = options.selector_icon.chars().count() + options.multi_select_icon.chars().count();
    let header = Arc::new(header);
    let height = u16::try_from(header(keys).lines().count()).unwrap_or(u16::MAX);
    if let Some(w) = terminal_size().and_then(|(cols, rows)| {
        let template = skim::tui::layout::LayoutTemplate::from_options(options, height);
        area_width(template.apply(Rect::new(0, 0, cols, rows)).header_area)
    }) {
        options.header = Some(header(&lay_out(keys, text_width(w, indent))));
    }

    for event in ["start", "focus"] {
        let header = Arc::clone(&header);
        let fit = ActionCallback::new_sync(move |app: &mut App| {
            let Some(w) = header_width(app) else {
                return Ok(Vec::new());
            };
            let text = header(&lay_out(keys, text_width(w, indent)));
            if app.header.header == text {
                return Ok(Vec::new());
            }
            app.header.header = text;
            Ok(vec![Event::Render])
        });
        let key = skim::binds::parse_key(event).expect("skim events parse");
        // First, before whatever else the event is bound to.
        options
            .keymap
            .entry(key)
            .or_default()
            .insert(0, Action::Custom(fit));
    }
}

fn text_width(area: u16, indent: usize) -> usize {
    usize::from(area).saturating_sub(indent)
}

fn area_width(area: Option<Rect>) -> Option<u16> {
    area.map(|a| a.width).filter(|&w| w > 0)
}

/// The header's width: from the last frame, or before the first one from the
/// terminal's size.
fn header_width(app: &App) -> Option<u16> {
    area_width(app.layout.header_area).or_else(|| {
        let (cols, rows) = terminal_size()?;
        area_width(
            app.layout_template
                .apply(Rect::new(0, 0, cols, rows))
                .header_area,
        )
    })
}

#[cfg(unix)]
fn terminal_size() -> Option<(u16, u16)> {
    // skim draws on the terminal whichever of these is one.
    [libc::STDERR_FILENO, libc::STDOUT_FILENO, libc::STDIN_FILENO]
        .into_iter()
        .find_map(|fd| {
            // SAFETY: TIOCGWINSZ writes a `winsize` and nothing else.
            let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
            let ok = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0;
            (ok && ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col, ws.ws_row))
        })
}

#[cfg(not(unix))]
fn terminal_size() -> Option<(u16, u16)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    fn entries(keys: &str) -> Vec<String> {
        keys.split('\n')
            .flat_map(|l| l.split(GAP))
            .filter(|e| !e.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn all_hints() -> Vec<&'static str> {
        let mut out = Vec::new();
        for lang in [Lang::Zh, Lang::En] {
            out.push(lang.fuzzy_keys(false));
            out.push(lang.fuzzy_keys(true));
            out.push(lang.tasks_keys());
        }
        out
    }

    #[test]
    fn lines_fit_entries_stay_whole_and_in_order() {
        for keys in all_hints() {
            let want = entries(keys);
            let widest = want.iter().map(|e| str_width(e)).max().unwrap();
            for width in [30, 40, 50, 60, 68, 80, 120] {
                let out = lay_out(keys, width);
                assert_eq!(entries(&out), want, "width {width}:\n{out}");
                for line in out.split('\n') {
                    assert!(
                        str_width(line) <= width.max(widest),
                        "width {width}: {line:?} is {} wide",
                        str_width(line)
                    );
                    // No entry is cut: every piece of the line is a whole entry.
                    for e in line.split(GAP) {
                        assert!(want.iter().any(|w| w == e), "{e:?} is not an entry");
                    }
                }
            }
        }
    }

    #[test]
    fn hints_that_fit_keep_their_two_lines() {
        for keys in all_hints() {
            assert_eq!(lay_out(keys, 120), keys);
            assert_eq!(lay_out(keys, 0), keys);
        }
    }

    #[test]
    fn a_line_too_wide_packs_every_entry_again() {
        let keys = "aa bb  cc dd  ee\nff";
        // Fits: the two lines stay as they are.
        assert_eq!(lay_out(keys, 16), keys);
        // Does not: the entries of both lines are packed together, in order.
        assert_eq!(lay_out(keys, 12), "aa bb  cc dd\nee  ff");
        assert_eq!(lay_out(keys, 6), "aa bb\ncc dd\nee  ff");
        // An entry wider than the width keeps its own line, whole.
        assert_eq!(lay_out(keys, 3), "aa bb\ncc dd\nee\nff");
    }

    #[test]
    fn wide_characters_count_two_columns() {
        // "Tab 多选" is 8 columns, "Esc 退出" 8: together with the gap, 18.
        assert_eq!(lay_out("Tab 多选  Esc 退出", 18), "Tab 多选  Esc 退出");
        assert_eq!(lay_out("Tab 多选  Esc 退出", 17), "Tab 多选\nEsc 退出");
    }

    #[test]
    fn the_68_column_list_of_the_demo_shows_every_entry() {
        // The demo's list header was 68 columns, minus the two row markers.
        for keys in all_hints() {
            for line in lay_out(keys, 66).split('\n') {
                assert!(str_width(line) <= 66, "{line:?}");
            }
        }
    }
}
