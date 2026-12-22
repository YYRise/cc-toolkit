//! Fuzzy finder UI built on skim: type to search titles (or, after Ctrl-T, the text of
//! every message), Enter to resume, Ctrl-O to mark favorites, Ctrl-R to rename, Alt-R to renew, Ctrl-X to delete, Ctrl-S
//! to sort by time or size, preview pane on the right.

use super::filter::row_tags;
use super::leftovers::LeftoverItem;
use super::open::{self, Reach, Went};
use super::theme::{self, Seg};
use super::{EXPIRY_ANSI, SOON_DAYS, export, helppage, hints, picked, range, renaming};
use super::{
    Heading, Marked, Model, Outcome, Sort, confirm_and_delete, display_title, no_color_unset,
    project_label, project_label_of, prompt, running_mark, toggle_favorites,
};
use crate::claude::delete::PartKind;
use crate::claude::parse::{Role, preview_messages};
use crate::claude::resume::{self, Place};
use crate::claude::session::Session;
use crate::claude::{rename, renew};
use crate::i18n::lang;
use crate::text::{
    char_width, human_size, pad_left, pad_right, short_time, str_width, truncate, wrap_ansi,
};
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use rayon::prelude::*;
use skim::binds::SkimEvent;
use skim::item::MatchedItem;
use skim::prelude::*;
use skim::tui::actions::ActionCallback;
use skim::tui::options::TuiLayout;
use std::collections::HashSet;
use std::fs::File;
use std::io::BufReader;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use unicode_width::UnicodeWidthStr;

/// A project header line in `--all-projects` mode. It cannot be selected: Tab and
/// Ctrl-A skip it, so skim's selection count is a count of sessions. skim draws such
/// rows dimmed and, with the cursor on one, leaves the preview pane as it was. When
/// the list starts with one, the cursor goes to the row below: see `PAST_HEADER`.
/// It matches no query: once something is typed the list is sessions only, and the
/// cursor is always on one.
struct HeaderRow {
    label: String,
    count: String,
    /// False when `NO_COLOR` is set.
    color: bool,
}

impl SkimItem for HeaderRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.label)
    }

    /// No part of the text is searched, so skim's engines match no query, an inverse
    /// one (`!word`) included. With nothing typed skim matches every row without
    /// asking, and the header is shown.
    fn get_matching_ranges(&self) -> Option<&[(usize, usize)]> {
        Some(&[])
    }

    fn display(&self, _ctx: DisplayContext) -> Line<'_> {
        if self.color {
            theme::group_line(&self.label, &self.count)
        } else {
            Line::from(format!("╭─ {}  {}", self.label, self.count))
        }
    }

    fn disabled(&self) -> bool {
        true
    }
}

/// One session line. Owns its data because skim needs `'static` items.
struct SessionRow {
    id: String,
    /// What is searched: time, size, id, title, running mark and, in all-projects mode,
    /// the project name.
    text: String,
    /// How many leading chars of `text` are shown. The project name is searchable but
    /// hidden, since the group header above already names the project.
    shown: usize,
    path: PathBuf,
    /// Bytes of the session's data besides the transcript.
    extra: u64,
    favorite: bool,
    /// Days until Claude Code's cleanup may delete it, and the period it goes by.
    days_left: i64,
    period: u64,
    title: String,
    project: String,
    /// Char ranges of the columns in `text`, styled by the theme.
    segs: Vec<(usize, usize, Seg)>,
    /// Char range of the title in `text`: the column that gets shorter when the row is
    /// too wide for the list.
    title_chars: (usize, usize),
    /// How many leading chars of `text` must fit in the list: through the running
    /// mark. A favorite's project after it may be cut off; the title matters more.
    fit_chars: usize,
    /// False when `NO_COLOR` is set.
    color: bool,
    /// Draw the tree line joining the row to its group header (all-projects mode).
    tree: bool,
}

impl SkimItem for SessionRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |ctx| {
            let base = ctx.base_style;
            // How skim draws a matched char.
            let matched = base.patch(ctx.matched_style);
            let matches = ctx.matches.clone();
            let mut width = ctx.container_width;
            if self.tree {
                width = width.saturating_sub(str_width(&theme::row_prefix().content));
            }
            // Let skim highlight the search matches on the full text first: it maps match
            // positions onto this exact string, so it must not be shortened beforehand.
            let mut line = take_chars(ctx.to_line(Cow::Borrowed(&self.text)), self.shown);
            if self.color {
                for &(start, end, seg) in &self.segs {
                    let style = theme::seg_style(seg);
                    // Keep search-match highlighting; color only the unmatched characters.
                    line = restyle_chars(line, start, end, |st| {
                        if st == base { st.patch(style) } else { st }
                    });
                }
            }
            // A long title gets shorter rather than pushing the running mark off screen.
            // A match among the chars cut off colors the ellipsis, so the row still shows
            // why it matched.
            line = shorten_chars(line, self.title_chars, self.fit_chars, width, |cut| {
                let hidden = matched_in(&matches, &self.text, cut);
                Span::styled("…", if hidden { matched } else { base })
            });
            if self.tree {
                line.spans.insert(0, theme::row_prefix());
            }
            line
        })
    }

    fn preview(&self, ctx: PreviewContext) -> ItemPreview {
        fit_preview(&self.preview_text(), self.color, &ctx)
    }
}

impl SessionRow {
    fn preview_text(&self) -> String {
        let l = lang();
        let theme::PreviewColors {
            title: accent,
            label: dim,
            user,
            assistant,
        } = theme::PREVIEW;
        let mut out = format!("\x1b[{accent}m{}\x1b[0m\n\n", self.title);
        out += &format!("\x1b[{dim}mID\x1b[0m    {}\n", self.id);
        if let Ok(meta) = std::fs::metadata(&self.path)
            && let Ok(modified) = meta.modified()
        {
            let t = DateTime::<Local>::from(modified).format("%Y-%m-%d %H:%M");
            let size = if self.extra == 0 {
                human_size(meta.len())
            } else {
                l.preview_size_split(
                    &human_size(meta.len() + self.extra),
                    &human_size(meta.len()),
                    &human_size(self.extra),
                )
            };
            out += &format!(
                "\x1b[{dim}m{}\x1b[0m  {t}   \x1b[{dim}m{}\x1b[0m  {size}\n",
                l.preview_modified(),
                l.preview_size(),
            );
        }
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m  {}\n",
            l.preview_project(),
            self.project
        );
        if self.favorite {
            out += &format!(
                "\x1b[{dim}m{}\x1b[0m  \x1b[38;5;220m★\x1b[0m\n",
                l.preview_favorite()
            );
        }
        out += &cleanup_lines(self.days_left, self.period, self.favorite);
        out += &format!("\x1b[{dim}m────────────────────────────────────────\x1b[0m\n");
        let messages = File::open(&self.path)
            .and_then(|f| preview_messages(BufReader::new(f), 30))
            .unwrap_or_default();
        for (role, text) in messages {
            let (color, name) = match role {
                Role::User => (user, "user"),
                Role::Assistant => (assistant, "assistant"),
            };
            out += &format!(
                "\x1b[{color}m[{name}]\x1b[0m {}\n\n",
                truncate_chars(&text, 300)
            );
        }
        out
    }
}

/// The preview's line on when Claude Code's cleanup may delete the session: orange
/// when soon, then how to keep sessions longer, when soon or for a favorite.
fn cleanup_lines(days_left: i64, period: u64, favorite: bool) -> String {
    let l = lang();
    let dim = theme::PREVIEW.label;
    let soon = days_left <= SOON_DAYS;
    let style = if soon { EXPIRY_ANSI } else { "" };
    let mut out = format!(
        "\x1b[{dim}m{}\x1b[0m  {style}{}\x1b[0m\n",
        l.preview_cleanup(),
        l.cleanup_expiry(days_left, period)
    );
    if soon || favorite {
        out += &format!("      \x1b[{dim}m{}\x1b[0m\n", l.keep_longer_hint());
    }
    out
}

/// Applies `f` to the style of the characters in `start..end` (char indices), splitting
/// spans at the range edges. Text is unchanged.
pub(super) fn restyle_chars<'a>(
    line: Line<'a>,
    start: usize,
    end: usize,
    f: impl Fn(Style) -> Style,
) -> Line<'a> {
    let mut out = Line::default().style(line.style);
    out.alignment = line.alignment;
    let mut pos = 0;
    for span in line.spans {
        let chars: Vec<char> = span.content.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let inside = (start..end).contains(&(pos + i));
            let mut j = i + 1;
            while j < chars.len() && (start..end).contains(&(pos + j)) == inside {
                j += 1;
            }
            let style = if inside { f(span.style) } else { span.style };
            out.push_span(Span::styled(chars[i..j].iter().collect::<String>(), style));
            i = j;
        }
        pos += chars.len();
    }
    out
}

/// `text` for skim's preview pane, its lines broken to fit (see `wrap_ansi`); without
/// colors when `color` is false. The pane is `ctx.width` columns with its border, one
/// column on its left, taken out.
pub(super) fn fit_preview(text: &str, color: bool, ctx: &PreviewContext) -> ItemPreview {
    let width = ctx.width.saturating_sub(1);
    if color {
        ItemPreview::AnsiText(wrap_ansi(text, width))
    } else {
        ItemPreview::Text(wrap_ansi(&strip_ansi(text), width))
    }
}

/// Removes SGR color sequences (`ESC [ ... m`), for `NO_COLOR`.
pub(super) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Keeps the first `n` chars of `line`, dropping the rest with their styles.
pub(super) fn take_chars(line: Line<'_>, n: usize) -> Line<'_> {
    let mut out = Line::default().style(line.style);
    out.alignment = line.alignment;
    let mut left = n;
    for span in line.spans {
        if left == 0 {
            break;
        }
        let count = span.content.chars().count();
        if count <= left {
            left -= count;
            out.push_span(span);
        } else {
            let head: String = span.content.chars().take(left).collect();
            out.push_span(Span::styled(head, span.style));
            left = 0;
        }
    }
    out
}

/// Drops the first `n` chars of `line`, keeping the styles of the rest.
fn skip_chars(line: Line<'_>, n: usize) -> Line<'_> {
    let mut out = Line::default().style(line.style);
    out.alignment = line.alignment;
    let mut left = n;
    for span in line.spans {
        let count = span.content.chars().count();
        if left >= count {
            left -= count;
            continue;
        }
        if left > 0 {
            let tail: String = span.content.chars().skip(left).collect();
            out.push_span(Span::styled(tail, span.style));
            left = 0;
        } else {
            out.push_span(span);
        }
    }
    out
}

/// Makes the first `fit` chars of `line` fit in `width` columns by cutting chars off
/// the end of the char range `start..end` and putting a one-column ellipsis in their
/// place, which `ellipsis` makes from the char range it replaces. Chars after `fit`
/// may still overflow. A line whose first `fit` chars fit comes back unchanged; when
/// even the whole range is not enough, all of it goes and the line stays too wide.
/// Columns are counted by `char_width`: skim, which cuts what it counts past the
/// list's edge, then keeps the first `fit` chars whole.
fn shorten_chars<'a>(
    line: Line<'a>,
    (start, end): (usize, usize),
    fit: usize,
    width: usize,
    ellipsis: impl FnOnce(Range<usize>) -> Span<'a>,
) -> Line<'a> {
    let chars: Vec<char> = line.spans.iter().flat_map(|s| s.content.chars()).collect();
    let fit_width: usize = chars[..fit.min(chars.len())]
        .iter()
        .map(|&c| char_width(c))
        .sum();
    let over = fit_width.saturating_sub(width);
    let end = end.min(chars.len());
    if over == 0 || start >= end {
        return line;
    }
    let need = over + 1;
    let mut cut = end;
    let mut freed = 0;
    while cut > start && freed < need {
        cut -= 1;
        freed += char_width(chars[cut]);
    }
    // "pagination…", not "pagination …".
    while cut > start && chars[cut - 1] == ' ' {
        cut -= 1;
    }
    let mut out = take_chars(line.clone(), cut);
    out.push_span(ellipsis(cut..end));
    out.spans.extend(skip_chars(line, end).spans);
    out
}

pub(super) fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// Search titles, or the text of every message (Ctrl-T switches).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Titles,
    Content,
}

/// What the key that closed the finder asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Resume,
    Fork,
    Copy,
    Delete,
    SwitchMode,
    Sort,
    Favorite,
    NewTab,
    Export,
    Rename,
    Renew,
    Help,
}

/// Keys besides Enter. Each closes skim and reports itself through `accept(<key>)`.
/// Ctrl-D and Ctrl-G stay skim's "quit", so muscle memory never deletes anything.
/// Alt-Enter only arrives when the terminal's Option key sends Esc+ (not iTerm's
/// default), so Ctrl-V does the same.
const KEY_BINDS: [(&str, Act); 11] = [
    ("ctrl-v", Act::NewTab),
    ("alt-enter", Act::NewTab),
    ("ctrl-f", Act::Fork),
    ("ctrl-y", Act::Copy),
    ("ctrl-o", Act::Favorite),
    ("ctrl-x", Act::Delete),
    ("ctrl-t", Act::SwitchMode),
    ("ctrl-s", Act::Sort),
    // skim's regex toggle, which cck does not use.
    ("ctrl-r", Act::Rename),
    // skim's "end of line" for the query; End does that too.
    ("ctrl-e", Act::Export),
    // Not in skim's default keys; arrives only when Option sends Esc+, like Alt-Enter.
    ("alt-r", Act::Renew),
];

/// What the help keys close skim with: `accept(help)`. Not a key name, so no key can
/// send it; the same for the three keys.
const HELP: &str = "help";

/// Keys that open the help page. F1 and Ctrl-H work any time; `?` only with nothing
/// typed, else it is a character of the query: skim reads `if-…(a+b)` as "if so a,
/// else b" (see `PAST_HEADER`), so the then branch types the `?` and the else branch
/// closes skim.
///
/// skim has Ctrl-H as backspace by default, which this replaces. The terminal's
/// Backspace key is a key of its own (0x7f, `bspace`), which keeps deleting. A
/// terminal that sends 0x08 for Backspace would open the help page instead.
const HELP_BINDS: [&str; 3] = [
    "f1:accept(help)",
    "ctrl-h:accept(help)",
    "?:if-query-not-empty(add-char(?)+accept(help))",
];

/// skim actions bound as they are, in both modes. Typing puts the cursor back on the
/// first match: skim keeps the cursor's row number, so Enter would open whatever
/// session the new matches put on that row. Ctrl-A selects every row shown, or
/// unselects them when all are selected, or inverts a partial selection: to pick a
/// whole project, filter by its name first. Home still moves to the start of the
/// query, which skim had on Ctrl-A.
const SKIM_BINDS: [&str; 2] = ["change:first", "ctrl-a:toggle-all"];

/// Bound when the list starts with a project header. With nothing typed the cursor
/// would sit on that header, where Enter does nothing and the preview pane stays as
/// it was: at the start, and after the query is cleared, which puts the cursor on
/// the first row (`change:first`). So each time a search is done (`result`, once the
/// new list is drawn) with nothing typed, the cursor goes to the first row and one
/// down, onto the first session. With a query nothing moves: headers are hidden
/// then, the first row is the first match. A list scrolled through stays where it
/// is: skim searches again only when the query or the items change.
///
/// skim reads `if-…(a+b)` as "if so a, else b", the rest after the first `+` going
/// to the else branch: `if-query-empty(first+down)` would move down whenever a query
/// is typed. Hence the inverse condition, with the chain as its else branch.
const PAST_HEADER: &str = "result:if-query-not-empty(ignore+first+down)";

/// Keys bound in a mode: sorting applies to the title list only. `header_first`: the
/// list starts with a project header.
fn binds(content: bool, header_first: bool) -> Vec<String> {
    KEY_BINDS
        .iter()
        .filter(|(_, a)| !(content && *a == Act::Sort))
        .map(|(k, _)| format!("{k}:accept({k})"))
        .chain(HELP_BINDS.iter().map(|b| b.to_string()))
        .chain(SKIM_BINDS.iter().map(|b| b.to_string()))
        .chain(range::BINDS.iter().map(|b| b.to_string()))
        .chain(header_first.then(|| PAST_HEADER.to_string()))
        .collect()
}

fn is_header(row: &Arc<dyn SkimItem>) -> bool {
    // Through the `dyn SkimItem`: `as_any` on the `Arc` would give the `Arc` itself.
    (**row).as_any().is::<HeaderRow>()
}

fn starts_with_header(items: &[Arc<dyn SkimItem>]) -> bool {
    items.first().is_some_and(is_header)
}

fn act_of(event: &Event) -> Act {
    match event {
        // Enter with rows selected (see `picked`): as Ctrl-X.
        Event::Action(Action::Accept(Some(key))) if key == picked::PICKED => Act::Delete,
        Event::Action(Action::Accept(Some(key))) if key == HELP => Act::Help,
        Event::Action(Action::Accept(Some(key))) if key == renaming::SAVE => Act::Rename,
        Event::Action(Action::Accept(Some(key))) => KEY_BINDS
            .iter()
            .find(|(k, _)| k == key)
            .map_or(Act::Resume, |&(_, a)| a),
        _ => Act::Resume,
    }
}

pub fn run(model: &mut Model) -> Result<()> {
    let l = lang();
    let color = no_color_unset();
    let mut mode = Mode::Titles;
    let mut query = String::new();
    // Built on the first switch to content mode, kept across switches.
    let mut index: Option<Vec<Arc<ContentRow>>> = None;
    // One line for the next header, e.g. why a key did nothing.
    let mut notice: Option<String> = None;
    // The row the cursor was on when the help page was opened, to put it back there.
    let mut cursor_row: Option<String> = None;
    loop {
        if model.total() == 0 && model.leftovers.is_empty() {
            println!("{}", l.no_sessions_left());
            return Ok(());
        }
        let (items, counts): (Vec<Arc<dyn SkimItem>>, String) = match mode {
            Mode::Titles => (rows(model, color), model.counts_label()),
            Mode::Content => {
                let index = index.get_or_insert_with(|| {
                    eprintln!("{}", l.indexing());
                    content_rows(model, color)
                });
                let items = index
                    .iter()
                    .map(|r| Arc::clone(r) as Arc<dyn SkimItem>)
                    .collect();
                (items, l.content_scope(index.len()))
            }
        };
        let content = mode == Mode::Content;
        let counts = match notice.take() {
            Some(n) => format!("{counts}\n\x1b[1;38;5;214m{n}\x1b[0m"),
            None => counts,
        };
        let scope = model.scope_label();
        let keys = l.fuzzy_keys(content);
        let header = theme::header(&scope, &counts, keys);
        let label = if content {
            l.content_prompt()
        } else {
            l.search_prompt()
        };
        let mut builder = SkimOptionsBuilder::default();
        builder
            .multi(true)
            .no_sort(true) // keep project groups and recency order while filtering
            // Message text is long: fuzzy matching would match almost anything.
            .exact(content)
            // Rows fit the list themselves (long titles get shorter, message text is
            // windowed around the match), so skim must not scroll them sideways: that
            // cut off the time and size columns while typing.
            .no_hscroll(true)
            .layout(TuiLayout::Reverse)
            .height("100%")
            .prompt(theme::prompt(label))
            .query(query.clone())
            .bind(binds(content, starts_with_header(&items)))
            .header(if color { header } else { strip_ansi(&header) })
            .selector_icon(theme::POINTER)
            .multi_select_icon(theme::MARKER)
            .separator(theme::SEPARATOR)
            .color(if color { theme::SKIM_COLOR } else { "bw" })
            .preview("")
            .preview_window("right:50%:wrap");
        let mut options = builder.build().map_err(|e| anyhow!("skim options: {e}"))?;
        range::install(&mut options, &items);
        picked::install(&mut options);
        // Ctrl-R edits in the query line; Enter there saves, see `renaming`.
        let titles = model
            .groups
            .iter()
            .flat_map(|g| g.sessions.iter())
            .map(|s| (s.id.clone(), s.title.clone()))
            .collect();
        let renaming = renaming::install(&mut options, titles, row_session_id, color);
        if let Some(key) = cursor_row.take() {
            restore_cursor(&mut options, key);
        }
        hints::install(&mut options, keys, move |k| {
            let h = theme::header(&scope, &counts, k);
            if color { h } else { strip_ansi(&h) }
        });

        let (tx, rx): (SkimItemSender, SkimItemReceiver) = unbounded();
        tx.send(items).map_err(|e| anyhow!("skim send: {e}"))?;
        drop(tx);

        let output = Skim::run_with(options, Some(rx)).map_err(|e| anyhow!("skim: {e}"))?;
        if output.is_abort {
            return Ok(());
        }
        query = output.query.clone();
        let act = act_of(&output.final_event);
        let renamed = renaming.take();
        match act {
            Act::SwitchMode => {
                mode = match mode {
                    Mode::Titles => Mode::Content,
                    Mode::Content => Mode::Titles,
                };
                continue;
            }
            Act::Help => {
                cursor_row = output.current.as_ref().and_then(row_key);
                helppage::show()?;
                continue;
            }
            Act::Rename => {
                // Back on the same row, whatever the new title does to the order.
                cursor_row = output.current.as_ref().and_then(row_key);
                if let Some(r) = renamed {
                    // The query line held the name: the search is the one before.
                    query = r.query;
                    notice = rename_session(model, &r.id, &r.name)?;
                    // The rows of message text carry the title.
                    index = None;
                } else if matches!(target(output.current.as_ref()), Target::Leftover) {
                    notice = Some(l.leftover_refused().to_string());
                }
                continue;
            }
            Act::Renew => {
                // Back on the same row; the list is rebuilt, so the ⌛ marks go.
                cursor_row = output.current.as_ref().and_then(row_key);
                let mut chosen = output.selected_items;
                if chosen.is_empty() {
                    chosen.extend(output.current);
                }
                let (ids, leftover_ids) = picked_ids(&chosen);
                if ids.is_empty() && leftover_ids.is_empty() {
                    continue; // only group headers
                }
                notice = renew_sessions(model, &ids, !leftover_ids.is_empty())?;
                // The rows of message text carry the countdown.
                index = None;
                continue;
            }
            Act::Sort => {
                model.sort = match model.sort {
                    Sort::Time => Sort::Size,
                    Sort::Size => Sort::Time,
                };
                continue;
            }
            Act::Resume | Act::Fork | Act::Copy | Act::NewTab => {
                // These act on the highlighted line only.
                let id = match target(output.current.as_ref()) {
                    Target::Session(id) => id,
                    Target::Leftover => {
                        notice = Some(l.leftover_refused().to_string());
                        continue;
                    }
                    Target::Nothing => continue, // a group header
                };
                let Some((s, g)) = model.find(&id) else {
                    continue;
                };
                if act == Act::NewTab {
                    // The list stays, to open more; come back only to read a notice.
                    let notice = match open::in_new_tab(model, s, g.cwd.as_deref()) {
                        Ok(Went::There) => continue,
                        Ok(Went::Notice(m)) => m,
                        Err(e) => format!("{e:#}"),
                    };
                    eprintln!("{notice}");
                    match prompt(l.return_prompt())? {
                        Some(a) if !a.trim().eq_ignore_ascii_case("q") => continue,
                        _ => return Ok(()),
                    }
                }
                if act == Act::Resume {
                    match open::place_of(model, &s.id) {
                        Place::Running { pid, tty } => {
                            match open::reach(pid, tty.as_deref()) {
                                Ok(Reach::There(m)) => {
                                    println!("{m}");
                                    return Ok(());
                                }
                                Ok(Reach::Attach(tmux)) => {
                                    eprintln!("{}", l.attaching_tmux(&tmux.shell_command()));
                                    let err = tmux.exec();
                                    bail!("{}", l.exec_failed("tmux", &err.to_string()));
                                }
                                Ok(Reach::Nowhere(m)) => eprintln!("{m}"),
                                Err(e) => eprintln!("{e:#}"),
                            }
                            match prompt(l.resume_anyway_prompt())? {
                                Some(a) if a.trim().eq_ignore_ascii_case("y") => {}
                                _ => continue,
                            }
                        }
                        Place::Background { job } => {
                            eprintln!("{}", l.attaching(&resume::attach_command(&job)));
                            let err = resume::exec_attach(&job);
                            bail!(
                                "{}",
                                l.exec_failed(
                                    &resume::claude_bin().to_string_lossy(),
                                    &err.to_string()
                                )
                            );
                        }
                        Place::Idle => {}
                    }
                }
                let plan = resume::plan(s, g.cwd.as_deref(), act == Act::Fork);
                let cmd = plan.shell_command();
                if act == Act::Copy {
                    if resume::copy_to_clipboard(&cmd) {
                        println!("{}", l.copied(&cmd));
                    } else {
                        println!("{}", l.no_clipboard(&cmd));
                    }
                    return Ok(());
                }
                if let Some(dir) = &plan.missing_dir {
                    eprintln!("{}", l.dir_missing(dir));
                }
                eprintln!("{}", l.resuming(&cmd));
                // Under the shell function of `cck init`, stay there once claude exits.
                if let Some(dir) = &plan.dir {
                    resume::tell_shell(dir);
                }
                let err = plan.exec();
                bail!(
                    "{}",
                    l.exec_failed(&resume::claude_bin().to_string_lossy(), &err.to_string())
                );
            }
            Act::Delete | Act::Favorite | Act::Export => {}
        }

        // Ctrl-X / Ctrl-O without Tab-selecting anything means "the highlighted line".
        let mut chosen = output.selected_items;
        if chosen.is_empty() {
            chosen.extend(output.current);
        }
        let (ids, leftover_ids) = picked_ids(&chosen);
        if act == Act::Export {
            if !leftover_ids.is_empty() {
                notice = Some(l.leftover_refused().to_string());
            }
            if ids.is_empty() {
                continue; // only leftovers or group headers
            }
            let picked: Vec<_> = ids.iter().filter_map(|id| model.find(id)).collect();
            match export::export(&picked, None) {
                Ok(report) => export::print_report(&report),
                Err(e) => eprintln!("{e:#}"),
            }
            match prompt(l.return_prompt())? {
                Some(a) if !a.trim().eq_ignore_ascii_case("q") => continue,
                _ => return Ok(()),
            }
        }
        if act == Act::Favorite {
            if !leftover_ids.is_empty() {
                notice = Some(l.leftover_refused().to_string());
            }
            if ids.is_empty() {
                continue; // only leftovers or group headers
            }
            match toggle_favorites(model, &ids)? {
                Marked::Quit => return Ok(()),
                Marked::Failed => match prompt(l.return_prompt())? {
                    Some(a) if !a.trim().eq_ignore_ascii_case("q") => {}
                    _ => return Ok(()),
                },
                Marked::Done | Marked::Cancelled => {}
            }
            model.reload_favorites();
            continue;
        }
        if ids.is_empty() && leftover_ids.is_empty() {
            continue; // only group headers were picked
        }
        let picked: Vec<&Session> = model
            .groups
            .iter()
            .flat_map(|g| &g.sessions)
            .filter(|s| ids.contains(&s.id))
            .collect();
        let picked_leftovers: Vec<&LeftoverItem> = model
            .leftovers
            .iter()
            .filter(|i| leftover_ids.iter().any(|id| id == i.id()))
            .collect();

        match confirm_and_delete(model, &picked, &picked_leftovers)? {
            Outcome::Quit => return Ok(()),
            Outcome::Unchanged | Outcome::Deleted => {}
        }
        match prompt(l.return_prompt())? {
            None => return Ok(()),
            Some(a) if a.trim().eq_ignore_ascii_case("q") => return Ok(()),
            Some(_) => {
                model.reload()?;
                if let Some(index) = &mut index {
                    index.retain(|r| model.find(&r.id).is_some());
                }
            }
        }
    }
}

/// Writes `name` as the title of session `id`. A refusal or a failure comes back as
/// the notice to show over the list; saving gives none.
fn rename_session(model: &mut Model, id: &str, name: &str) -> Result<Option<String>> {
    let Some((s, _)) = model.find(id) else {
        return Ok(None);
    };
    match rename::rename(&model.config, s, name) {
        Ok(_) => {
            model.reload()?;
            Ok(None)
        }
        Err(e) => Ok(Some(format!("{e:#}"))),
    }
}

/// Renews the sessions `ids` and reloads the list. The notice for the header says how
/// many were renewed and why some were not (`leftover_picked`: leftovers cannot be).
fn renew_sessions(
    model: &mut Model,
    ids: &[String],
    leftover_picked: bool,
) -> Result<Option<String>> {
    let l = lang();
    let mut done = 0;
    let mut problems: Vec<String> = Vec::new();
    for id in ids {
        let Some((s, _)) = model.find(id) else {
            continue;
        };
        match renew::renew(&model.config, s) {
            Ok(()) => done += 1,
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    if leftover_picked {
        problems.push(l.leftover_refused().to_string());
    }
    model.reload()?;
    let mut parts = Vec::new();
    if done > 0 {
        parts.push(l.renewed_count(done));
    }
    parts.extend(problems.into_iter().take(1));
    Ok((!parts.is_empty()).then(|| parts.join("; ")))
}

/// Identifies a row across runs of skim (rows are made anew each time): the session
/// of a session or leftover row; the session and the text of a message row.
fn row_key(m: &MatchedItem) -> Option<String> {
    if let Some(r) = m.downcast_item::<SessionRow>() {
        return Some(r.id.clone());
    }
    if let Some(r) = m.downcast_item::<ContentRow>() {
        return Some(format!("{}\0{}", r.id, r.text));
    }
    row_leftover_id(m)
}

/// Puts the cursor on the row with `key` once the list is drawn, as the list was
/// when skim was closed for the help page. Tries on each `result` (a search done)
/// until the row is found; typing is `change`, which gives it up, so it never pulls
/// the cursor back from a later search. Bound after `PAST_HEADER`, which it
/// overrides.
fn restore_cursor(options: &mut SkimOptions, key: String) {
    let done = Arc::new(AtomicBool::new(false));
    let search = {
        let done = Arc::clone(&done);
        ActionCallback::new_sync(move |app: &mut skim::tui::App| {
            if done.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            let list = &mut app.item_list;
            list.jump_to_first();
            for _ in 0..list.count() {
                if list.selected().as_ref().and_then(row_key).as_deref() == Some(&key) {
                    done.store(true, Ordering::Relaxed);
                    return Ok(vec![Event::RunPreview]);
                }
                list.scroll_by(1);
            }
            list.jump_to_first();
            Ok(Vec::new())
        })
    };
    options
        .keymap
        .entry(SkimEvent::Result.key_event())
        .or_default()
        .push(Action::Custom(search));
    let give_up = ActionCallback::new_sync(move |_app: &mut skim::tui::App| {
        done.store(true, Ordering::Relaxed);
        Ok(Vec::new())
    });
    options
        .keymap
        .entry(SkimEvent::Change.key_event())
        .or_default()
        .push(Action::Custom(give_up));
}

/// Session id of a picked line; `None` for group headers and leftovers.
fn row_session_id(m: &MatchedItem) -> Option<String> {
    if let Some(r) = m.downcast_item::<SessionRow>() {
        return Some(r.id.clone());
    }
    m.downcast_item::<ContentRow>().map(|r| r.id.clone())
}

/// Session id of a picked leftover line.
fn row_leftover_id(m: &MatchedItem) -> Option<String> {
    m.downcast_item::<LeftoverRow>().map(|r| r.id.clone())
}

/// What the highlighted line is, for the keys that act on it alone.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Session(String),
    /// Nothing to resume, copy, open or mark: those keys refuse it.
    Leftover,
    /// A group header, or no line at all.
    Nothing,
}

fn target(current: Option<&MatchedItem>) -> Target {
    let Some(m) = current else {
        return Target::Nothing;
    };
    match (row_session_id(m), row_leftover_id(m)) {
        (Some(id), _) => Target::Session(id),
        (None, Some(_)) => Target::Leftover,
        (None, None) => Target::Nothing,
    }
}

/// Ids of the sessions and of the leftovers among picked lines, in order, each once.
/// Group headers have none; the content rows of one session give one id, adjacent or
/// not.
fn picked_ids(chosen: &[MatchedItem]) -> (Vec<String>, Vec<String>) {
    fn unique(ids: impl Iterator<Item = String>) -> Vec<String> {
        let mut seen = HashSet::new();
        ids.filter(|id| seen.insert(id.clone())).collect()
    }
    (
        unique(chosen.iter().filter_map(row_session_id)),
        unique(chosen.iter().filter_map(row_leftover_id)),
    )
}

/// One message in content mode. Only the message text is searched.
struct ContentRow {
    id: String,
    text: String,
    role: Role,
    /// Short form for the row; the preview shows the full date.
    time: String,
    modified: SystemTime,
    size: u64,
    project: String,
    title: String,
    /// As in [`SessionRow`].
    days_left: i64,
    period: u64,
    color: bool,
}

/// Chars of context kept before the first match.
const LEAD: usize = 12;

impl SkimItem for ContentRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |ctx| {
            let first = first_match(&ctx.matches, &self.text);
            let width = ctx.container_width;
            let skip = first.saturating_sub(LEAD);
            let style = |seg| {
                if self.color {
                    theme::seg_style(seg)
                } else {
                    Style::default()
                }
            };
            let (who, who_style) = match self.role {
                Role::User => ("user  ", theme::role_style(Role::User, self.color)),
                Role::Assistant => ("claude", theme::role_style(Role::Assistant, self.color)),
            };
            let mut line = Line::from(vec![
                Span::styled(self.time.clone(), style(Seg::Time)),
                Span::raw("  "),
                Span::styled(self.id[..8].to_string(), style(Seg::Id)),
                Span::raw("  "),
                Span::styled(who, who_style),
                Span::raw("  "),
            ]);
            if skip > 0 {
                line.spans.push(Span::raw("…"));
            }
            // Highlight on the full text (see SessionRow::display), then show the window
            // that fits after the columns above, from a little before the first match.
            let room = width.saturating_sub(line.spans.iter().map(|s| str_width(&s.content)).sum());
            let mut used = 0;
            let fits = self
                .text
                .chars()
                .skip(skip)
                .take_while(|&c| {
                    used += char_width(c);
                    used <= room
                })
                .count();
            let body = take_chars(
                skip_chars(ctx.to_line(Cow::Borrowed(&self.text)), skip),
                fits,
            );
            line.spans.extend(body.spans);
            line
        })
    }

    fn preview(&self, ctx: PreviewContext) -> ItemPreview {
        fit_preview(&self.preview_text(), self.color, &ctx)
    }
}

impl ContentRow {
    fn preview_text(&self) -> String {
        let l = lang();
        let theme::PreviewColors {
            title: accent,
            label: dim,
            user,
            assistant,
        } = theme::PREVIEW;
        let mut out = format!("\x1b[{accent}m{}\x1b[0m\n\n", self.title);
        out += &format!("\x1b[{dim}mID\x1b[0m    {}\n", self.id);
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m  {}   \x1b[{dim}m{}\x1b[0m  {}\n",
            l.preview_modified(),
            DateTime::<Local>::from(self.modified).format("%Y-%m-%d %H:%M"),
            l.preview_size(),
            human_size(self.size)
        );
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m  {}\n",
            l.preview_project(),
            self.project
        );
        out += &cleanup_lines(self.days_left, self.period, false);
        out += &format!("\x1b[{dim}m────────────────────────────────────────\x1b[0m\n");
        let (color, name) = match self.role {
            Role::User => (user, "user"),
            Role::Assistant => (assistant, "assistant"),
        };
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m  \x1b[{color}m[{name}]\x1b[0m\n\n{}\n",
            l.preview_message(),
            truncate_chars(&self.text, 4000)
        );
        out
    }
}

/// Char index of the first matched char.
fn first_match(matches: &Matches, text: &str) -> usize {
    match matches {
        Matches::CharIndices(v) => v.first().copied().unwrap_or(0),
        Matches::CharRange(start, _) => *start,
        Matches::ByteRange(start, _) => text.get(..*start).map_or(0, |head| head.chars().count()),
        Matches::None => 0,
    }
}

/// Whether a search match falls on a char in `range` of `text`.
fn matched_in(matches: &Matches, text: &str, range: Range<usize>) -> bool {
    let chars = |byte: usize| text.get(..byte).map(|head| head.chars().count());
    let overlaps = |start: usize, end: usize| start < range.end && range.start < end;
    match matches {
        Matches::CharIndices(v) => v.iter().any(|i| range.contains(i)),
        Matches::CharRange(start, end) => overlaps(*start, *end),
        Matches::ByteRange(start, end) => match (chars(*start), chars(*end)) {
            (Some(start), Some(end)) => overlaps(start, end),
            _ => false,
        },
        Matches::None => false,
    }
}

/// Every user/assistant message of every session on screen, read in parallel.
/// Sessions keep their list order; messages keep their order inside a session.
fn content_rows(model: &Model, color: bool) -> Vec<Arc<ContentRow>> {
    let sessions: Vec<(&Session, String)> = model
        .groups
        .iter()
        .flat_map(|g| {
            let project = project_label(g);
            g.sessions.iter().map(move |s| (s, project.clone()))
        })
        .collect();
    sessions
        .par_iter()
        .map(|(s, project)| {
            let messages = File::open(&s.path)
                .and_then(|f| preview_messages(BufReader::with_capacity(256 * 1024, f), usize::MAX))
                .unwrap_or_default();
            let time = short_time(s.modified);
            let title = display_title(s).to_string();
            let days_left = model.days_left(s);
            messages
                .into_iter()
                .map(|(role, text)| {
                    Arc::new(ContentRow {
                        id: s.id.clone(),
                        text,
                        role,
                        time: time.clone(),
                        modified: s.modified,
                        size: s.total_size(),
                        project: project.clone(),
                        title: title.clone(),
                        days_left,
                        period: model.cleanup_days,
                        color,
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .collect()
}

/// What is left of a session whose transcript is gone, in the list by size. Tab and
/// Ctrl-X select and delete it; the keys that resume, copy, open or mark a session
/// refuse it.
struct LeftoverRow {
    id: String,
    /// What is searched: time, size, id, tag and title shown, then the project (in
    /// all-projects mode) and the word "leftover", hidden.
    text: String,
    /// How many leading chars of `text` are shown.
    shown: usize,
    segs: Vec<(usize, usize, Seg)>,
    /// Char range of the title in `text`: it gets shorter when the row is too wide.
    title_chars: (usize, usize),
    /// How many leading chars of `text` must fit in the list: through the title.
    fit_chars: usize,
    color: bool,
    /// Built with the row: it needs no file reads.
    preview: String,
}

impl SkimItem for LeftoverRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |ctx| {
            // As in SessionRow::display: highlight on the full text, color, then shorten
            // the title; a match among the chars cut off colors the ellipsis.
            let base = ctx.base_style;
            let matched = base.patch(ctx.matched_style);
            let matches = ctx.matches.clone();
            let width = ctx.container_width;
            let mut line = take_chars(ctx.to_line(Cow::Borrowed(&self.text)), self.shown);
            if self.color {
                for &(start, end, seg) in &self.segs {
                    let style = theme::seg_style(seg);
                    line = restyle_chars(line, start, end, |st| {
                        if st == base { st.patch(style) } else { st }
                    });
                }
            }
            shorten_chars(line, self.title_chars, self.fit_chars, width, |cut| {
                let hidden = matched_in(&matches, &self.text, cut);
                Span::styled("…", if hidden { matched } else { base })
            })
        })
    }

    fn preview(&self, ctx: PreviewContext) -> ItemPreview {
        fit_preview(&self.preview, self.color, &ctx)
    }
}

/// `MM-DD HH:MM  SIZE  ID8  [project]  leftover  first prompt (from prompt history)`
fn leftover_row(
    model: &Model,
    item: &LeftoverItem,
    place: ProjectPlace,
    color: bool,
) -> Arc<dyn SkimItem> {
    let l = lang();
    let mut row = RowText::default();
    row.push(&short_time(item.modified()), Seg::Time);
    row.push(
        &pad_left(&human_size(item.size()), 6),
        Seg::Size(item.size()),
    );
    row.push(&item.id()[..8], Seg::Id);
    if let ProjectPlace::Column(width) = place {
        let label = project_tail(item.project_label());
        row.push(&pad_right(&label, width), Seg::Project);
    }
    row.push(l.leftover_tag(), Seg::Leftover);
    let title = truncate(item.title(), 200);
    let recalled = item.first_prompt.is_some();
    row.push(&title, if recalled { Seg::Title } else { Seg::Note });
    let title_chars = (row.chars - title.chars().count(), row.chars);
    let fit_chars = row.chars;
    if recalled {
        row.push_after("", l.recalled_mark(), Seg::Note);
    }
    let shown = row.chars;
    // Searchable but hidden: the project, and the word "leftover", so typing it
    // narrows the list to leftovers.
    if model.all {
        row.push(item.project_label(), Seg::Title);
    }
    row.push(l.leftover_word(), Seg::Title);
    Arc::new(LeftoverRow {
        id: item.id().to_string(),
        text: row.text,
        shown,
        segs: row.segs,
        title_chars,
        fit_chars,
        color,
        preview: leftover_preview(model, item),
    })
}

/// Why it is a leftover, when it changed, what remains of it and its first prompt.
fn leftover_preview(model: &Model, item: &LeftoverItem) -> String {
    let l = lang();
    let theme::PreviewColors {
        title: accent,
        label: dim,
        user,
        ..
    } = theme::PREVIEW;
    let rule = format!("\x1b[{dim}m────────────────────────────────────────\x1b[0m\n");
    let mut out = format!("\x1b[{accent}m{}\x1b[0m", item.title());
    if item.first_prompt.is_some() {
        out += &format!("\x1b[{dim}m{}\x1b[0m", l.recalled_mark());
    }
    out += &format!("\n\n\x1b[38;5;214m{}\x1b[0m\n\n", l.leftover_reason());
    out += &format!("\x1b[{dim}mID\x1b[0m    {}\n", item.id());
    out += &format!(
        "\x1b[{dim}m{}\x1b[0m  {}   \x1b[{dim}m{}\x1b[0m  {}\n",
        l.preview_modified(),
        DateTime::<Local>::from(item.modified()).format("%Y-%m-%d %H:%M"),
        l.preview_size(),
        human_size(item.size())
    );
    out += &format!(
        "\x1b[{dim}m{}\x1b[0m  {}\n",
        l.preview_project(),
        item.project_label()
    );
    out += &rule;
    out += &format!("\x1b[{dim}m{}\x1b[0m\n", l.leftover_parts());
    for part in &item.leftover.parts {
        let path = part.path.strip_prefix(&model.config).unwrap_or(&part.path);
        let kind = PartKind::of(&model.config, &part.path).map_or("", |k| l.part_label(k));
        out += &format!(
            "  {}  {}  \x1b[{dim}m{kind}\x1b[0m\n",
            pad_left(&human_size(part.size), 6),
            path.display()
        );
    }
    if let Some(prompt) = &item.first_prompt {
        let history = project_label_of(&model.config.join("history.jsonl").to_string_lossy());
        out += &rule;
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m\n\x1b[{user}m[user]\x1b[0m {}\n",
            l.first_prompt_label(&history),
            truncate_chars(prompt, 500)
        );
    }
    out += &rule;
    out += &format!("\x1b[1m{}\x1b[0m\n", l.leftover_delete_hint());
    out
}

fn rows(model: &Model, color: bool) -> Vec<Arc<dyn SkimItem>> {
    match model.sort {
        Sort::Time => grouped_rows(model, color),
        Sort::Size => sized_rows(model, color),
    }
}

/// By time: favorites first, then each project. In all-projects mode each block gets
/// a header, and favorite rows name their project since they come from several.
fn grouped_rows(model: &Model, color: bool) -> Vec<Arc<dyn SkimItem>> {
    let l = lang();
    let mut rows: Vec<Arc<dyn SkimItem>> = Vec::new();
    for (heading, sessions) in model.sections() {
        let favorites = matches!(heading, Heading::Favorites);
        if model.all {
            let label = match heading {
                Heading::Favorites => l.favorites_group().to_string(),
                Heading::Project(g) => project_label(g),
            };
            let count = l.session_count(sessions.len());
            rows.push(Arc::new(HeaderRow {
                label,
                count,
                color,
            }));
        }
        for (s, g) in sessions {
            let place = if favorites && model.all {
                ProjectPlace::AfterTitle
            } else {
                ProjectPlace::Hidden
            };
            rows.push(session_row(model, s, &project_label(g), place, color));
        }
    }
    rows
}

/// By size: one flat list, largest first, leftovers among the sessions: this is the
/// list for finding what to delete. In all-projects mode each row names its project,
/// since there are no group headers.
fn sized_rows(model: &Model, color: bool) -> Vec<Arc<dyn SkimItem>> {
    let rows: Vec<(&Session, String)> = model
        .ordered()
        .into_iter()
        .map(|(s, g)| (s, project_label(g)))
        .collect();
    // As wide as the longest name in it, a leftover's too: short names leave the
    // titles more room.
    let width = rows
        .iter()
        .map(|(_, label)| project_tail(label).width())
        .chain(
            model
                .leftovers
                .iter()
                .map(|i| project_tail(i.project_label()).width()),
        )
        .max()
        .unwrap_or(0);
    let place = if model.all {
        ProjectPlace::Column(width)
    } else {
        ProjectPlace::Hidden
    };
    let mut all: Vec<(u64, Arc<dyn SkimItem>)> = rows
        .iter()
        .map(|(s, label)| (s.total_size(), session_row(model, s, label, place, color)))
        .collect();
    all.extend(
        model
            .leftovers
            .iter()
            .map(|i| (i.size(), leftover_row(model, i, place, color))),
    );
    // Stable: the sessions are in order already, and come before leftovers of the
    // same size.
    all.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    all.into_iter().map(|(_, row)| row).collect()
}

/// Widest the project column in the by-size list gets.
const PROJECT_WIDTH: usize = 16;

/// The running mark in the by-size list, which is for finding what to delete: the
/// dot alone leaves a long title room. The word stays searchable.
const RUNNING_DOT: &str = "●";

/// Where a row shows its project's name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectPlace {
    /// Not shown (only searchable): a header above names the project.
    Hidden,
    /// A column this wide before the title, for scanning the by-size list.
    Column(usize),
    /// Dimmed after the title, in the favorites block, where the title matters more.
    AfterTitle,
}

fn session_row(
    model: &Model,
    s: &Session,
    project: &str,
    place: ProjectPlace,
    color: bool,
) -> Arc<dyn SkimItem> {
    let mut row = RowText::default();
    row.push(&short_time(s.modified), Seg::Time);
    row.push(
        &pad_left(&human_size(s.total_size()), 6),
        Seg::Size(s.total_size()),
    );
    row.push(&s.id[..8], Seg::Id);
    if let ProjectPlace::Column(width) = place {
        row.push(&pad_right(&project_tail(project), width), Seg::Project);
    }
    let favorite = model.is_favorite(s);
    if favorite {
        row.push("★", Seg::Favorite);
    }
    let title = truncate(display_title(s), 200);
    if favorite {
        // One space after the star, as in `cck s -l`.
        row.push_after(" ", &title, Seg::Title);
    } else {
        row.push(&title, Seg::Title);
    }
    let title_chars = (row.chars - title.chars().count(), row.chars);
    if let Some(mark) = model.expiry_mark(s) {
        row.push(&mark, Seg::Expiry);
    }
    let running = model.is_running(s);
    let dot = model.sort == Sort::Size;
    if running {
        let mark = if dot {
            RUNNING_DOT.to_string()
        } else {
            running_mark()
        };
        row.push(&mark, Seg::Mark);
    }
    let fit_chars = row.chars;
    if place == ProjectPlace::AfterTitle {
        row.push(&format!("· {}", project_tail(project)), Seg::Note);
    }
    let shown = row.chars;
    // Searchable but hidden: the project path (all-projects mode) and the tags
    // `is:fav`, `is:run`, `is:due`, `p:<project>`, `b:<branch>` (same in every UI
    // language), so `'is:fav` narrows the list to favorites.
    if model.all {
        row.push(project, Seg::Title);
    }
    let project_name = project.rsplit('/').next().unwrap_or(project);
    for tag in row_tags(model, s, project_name) {
        row.push(&tag, Seg::Title);
    }
    Arc::new(SessionRow {
        id: s.id.clone(),
        text: row.text,
        shown,
        path: s.path.clone(),
        extra: s.extra,
        favorite,
        days_left: model.days_left(s),
        period: model.cleanup_days,
        title: display_title(s).to_string(),
        project: project.to_string(),
        segs: row.segs,
        title_chars,
        fit_chars,
        color,
        tree: model.all && model.sort == Sort::Time,
    })
}

/// Last path component of a project label, cut to the project column.
fn project_tail(label: &str) -> String {
    let tail = label.rsplit('/').next().unwrap_or(label);
    truncate(tail, PROJECT_WIDTH)
}

/// Builds a row's text from columns separated by two spaces, recording each column's
/// char range.
#[derive(Default)]
struct RowText {
    text: String,
    chars: usize,
    segs: Vec<(usize, usize, Seg)>,
}

impl RowText {
    fn push(&mut self, s: &str, seg: Seg) {
        self.push_after("  ", s, seg);
    }

    /// Like `push`, with `sep` instead of the usual two spaces.
    fn push_after(&mut self, sep: &str, s: &str, seg: Seg) {
        if !self.text.is_empty() {
            self.text.push_str(sep);
            self.chars += sep.chars().count();
        }
        let start = self.chars;
        self.text.push_str(s);
        self.chars += s.chars().count();
        self.segs.push((start, self.chars, seg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;
    use skim::Matches;

    #[test]
    fn running_mark_is_green_but_matches_stay_highlighted() {
        let base = Style::default();
        let matched = Style::default().fg(Color::Cyan);
        let ctx = DisplayContext {
            score: 0,
            matches: Matches::CharIndices(vec![0, 6]), // "a" and "运"
            container_width: 80,
            base_style: base,
            matched_style: matched,
        };
        let text = "ab  ● 运行中  [p]";
        let line = ctx.to_line(Cow::Borrowed(text));
        let running = theme::seg_style(Seg::Mark);
        let line = restyle_chars(
            line,
            4,
            9,
            |st| {
                if st == base { st.patch(running) } else { st }
            },
        );

        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered, text);
        let style_of = |c: char| {
            line.spans
                .iter()
                .find(|s| s.content.contains(c))
                .map(|s| s.style)
                .unwrap()
        };
        assert_eq!(style_of('a'), matched);
        assert_eq!(style_of('b'), base);
        assert_eq!(style_of('●'), running);
        assert_eq!(style_of('运'), matched);
        assert_eq!(style_of('行'), running);
        assert_eq!(style_of('中'), running);
        assert_eq!(style_of('['), base);
    }

    #[test]
    fn project_column_shows_the_last_path_part() {
        assert_eq!(
            project_tail("~/work/osaka/projects/dalveyVault"),
            "dalveyVault"
        );
        assert_eq!(project_tail("~"), "~");
        assert!(project_tail("~/a/a-very-long-project-name-here").width() <= PROJECT_WIDTH);
    }

    #[test]
    fn strip_ansi_removes_colors_only() {
        assert_eq!(
            strip_ansi("\x1b[1;38;5;212m 所有 \x1b[0m x\ny"),
            " 所有  x\ny"
        );
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn take_chars_keeps_styles_and_cuts_inside_a_span() {
        let green = Style::default().fg(Color::Green);
        let line = Line::from(vec![
            Span::raw("ab"),
            Span::styled("运行中", green),
            Span::raw("xy"),
        ]);
        let cut = take_chars(line.clone(), 4);
        let text: String = cut.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "ab运行");
        assert_eq!(cut.spans[1].style, green);
        assert_eq!(take_chars(line.clone(), 0).spans.len(), 0);
        assert_eq!(take_chars(line, 99).spans.len(), 3);
    }

    #[test]
    fn skip_chars_keeps_styles_and_cuts_inside_a_span() {
        let green = Style::default().fg(Color::Green);
        let line = Line::from(vec![
            Span::raw("ab"),
            Span::styled("运行中", green),
            Span::raw("cd"),
        ]);
        let cut = skip_chars(line.clone(), 3);
        let text: String = cut.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "行中cd");
        assert_eq!(cut.spans[0].style, green);
        assert_eq!(skip_chars(line.clone(), 0).spans.len(), 3);
        assert_eq!(skip_chars(line, 99).spans.len(), 0);
    }

    #[test]
    fn a_long_title_gets_shorter_and_the_running_mark_stays() {
        let green = Style::default().fg(Color::Green);
        let text = |l: &Line| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        };
        let ell = || |_: Range<usize>| Span::raw("…");

        // "Server-side pagination for tables" is chars 7..40; the line is 51 wide.
        let line = Line::from(vec![
            Span::raw("12-07  Server-side pagination for tables  "),
            Span::styled("● running", green),
        ]);
        let title = (7, 40);
        assert_eq!(
            text(&shorten_chars(line.clone(), title, 51, 51, ell())),
            text(&line)
        );
        let cut = shorten_chars(line.clone(), title, 51, 40, ell());
        assert_eq!(text(&cut), "12-07  Server-side paginatio…  ● running");
        assert_eq!(cut.width(), 40);
        assert_eq!(cut.spans.last().unwrap().style, green);
        // A cut right after a space drops the space too.
        let cut = shorten_chars(line.clone(), title, 51, 46, ell());
        assert_eq!(text(&cut), "12-07  Server-side pagination for…  ● running");
        // Not enough room even without a title: all of it goes, the line stays wide.
        assert_eq!(
            text(&shorten_chars(line.clone(), title, 51, 10, ell())),
            "12-07  …  ● running"
        );
        // Only the first `fit` chars must fit: here through the title, so the mark
        // after it may overflow and nothing is cut.
        let cut = shorten_chars(line.clone(), title, 40, 40, ell());
        assert_eq!(text(&cut), text(&line));

        // CJK chars are two columns wide.
        let line = Line::from(vec![
            Span::raw("表格改成服务端分页  "),
            Span::styled("● 运行中", green),
        ]);
        let cut = shorten_chars(line, (0, 9), 16, 20, ell());
        assert_eq!(text(&cut), "表格改成…  ● 运行中");
        assert!(cut.width() <= 20);
    }

    #[test]
    fn message_text_fits_the_list_by_columns() {
        let text = format!(
            "{}幂等键 idempotency key{}",
            "前".repeat(30),
            "后".repeat(40)
        );
        let row = ContentRow {
            id: "0123abcd-0000-4000-8000-000000000001".into(),
            text: text.clone(),
            role: Role::User,
            time: "12-07 11:27".into(),
            modified: SystemTime::UNIX_EPOCH,
            size: 1,
            project: "p".into(),
            title: "t".into(),
            days_left: 30,
            period: 30,
            color: false,
        };
        let at = text.chars().position(|c| c == '幂').unwrap();
        for width in [50, 68, 90] {
            let ctx = DisplayContext {
                score: 0,
                matches: Matches::CharRange(at, at + 3),
                container_width: width,
                base_style: Style::default(),
                matched_style: Style::default(),
            };
            let line: String = row
                .display(ctx)
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect();
            // Two-column chars used to be taken one per column: skim had to cut the row.
            assert!(skim_width(&line) <= width, "{width}: {line:?}");
            assert!(skim_width(&line) >= width - 1, "{width}: {line:?}");
            // Twelve chars before the match, then the match, where there is room.
            if width >= 68 {
                assert!(line.contains("…前前前前前前前前前前前前幂等键"), "{line:?}");
            }
        }
    }

    #[test]
    fn first_match_is_a_char_index() {
        let text = "幂等键 key";
        assert_eq!(first_match(&Matches::None, text), 0);
        assert_eq!(first_match(&Matches::CharIndices(vec![4, 5]), text), 4);
        assert_eq!(first_match(&Matches::CharRange(2, 3), text), 2);
        // "幂等键 " is 10 bytes and 4 chars.
        assert_eq!(first_match(&Matches::ByteRange(10, 13), text), 4);
        // A byte offset inside a char must not panic.
        assert_eq!(first_match(&Matches::ByteRange(1, 3), text), 0);
    }

    fn matched(row: Arc<dyn SkimItem>) -> MatchedItem {
        MatchedItem::new(
            row,
            skim::Rank::default(),
            None,
            &skim::item::RankBuilder::default(),
        )
    }

    /// The list by size of the fixture in `leftovers::tests`: session `S` and three
    /// leftovers, by size.
    #[test]
    fn leftovers_join_the_list_by_size_only() {
        use super::super::leftovers::tests::{A, B, C, S, config, model};
        let dir = config();
        let mut m = model(dir.path(), true);
        let order = |m: &Model| -> Vec<String> {
            rows(m, false)
                .iter()
                .filter_map(|r| {
                    let any = (**r).as_any();
                    any.downcast_ref::<SessionRow>()
                        .map(|r| r.id.clone())
                        .or_else(|| any.downcast_ref::<LeftoverRow>().map(|r| r.id.clone()))
                })
                .collect()
        };
        // By time: sessions only.
        assert_eq!(order(&m), [S]);
        m.sort = Sort::Size;
        // 3000, 200, 80-odd (the transcript), 10 bytes.
        assert_eq!(order(&m), [A, B, S, C]);
    }

    #[test]
    fn a_leftover_row_shows_what_it_is_and_hides_what_is_only_searched() {
        use super::super::leftovers::tests::{A, C, config, model};
        let l = lang();
        let dir = config();
        let mut m = model(dir.path(), true);
        m.sort = Sort::Size;
        let rows = rows(&m, false);
        let leftover = |id: &str| {
            rows.iter()
                .find_map(|r| {
                    (**r)
                        .as_any()
                        .downcast_ref::<LeftoverRow>()
                        .filter(|r| r.id == id)
                })
                .unwrap()
        };
        let a = leftover(A);
        let shown: String = a.text.chars().take(a.shown).collect();
        assert!(shown.contains("aaaaaaaa"), "{shown}");
        assert!(
            shown.ends_with(&format!(
                "{}  fix the login bug{}",
                l.leftover_tag(),
                l.recalled_mark()
            )),
            "{shown}"
        );
        // Searchable but not shown: the project and the word "leftover".
        let hidden: String = a.text.chars().skip(a.shown).collect();
        assert!(hidden.contains("/w/app") && hidden.contains(l.leftover_word()));
        let title: String = a
            .text
            .chars()
            .skip(a.title_chars.0)
            .take(a.title_chars.1 - a.title_chars.0)
            .collect();
        assert_eq!(title, "fix the login bug");

        let preview = strip_ansi(&a.preview);
        let at = |needle: &str| {
            preview
                .find(needle)
                .unwrap_or_else(|| panic!("{needle:?} not in {preview}"))
        };
        // In this order: why, which, what remains, the first prompt, what to do.
        let order = [
            at(l.leftover_reason()),
            at(A),
            at(&format!("file-history/{A}")),
            at(&format!("projects/-w-app/{A}")),
            at("[user] fix the login bug"),
            at(l.leftover_delete_hint()),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{preview}");
        assert!(preview.contains(l.part_label(PartKind::FileHistory)));
        assert!(preview.trim_end().ends_with(l.leftover_delete_hint()));

        let c = leftover(C);
        let shown: String = c.text.chars().take(c.shown).collect();
        assert!(shown.ends_with(l.no_transcript()), "{shown}");
        assert!(!strip_ansi(&c.preview).contains("[user]"));
    }

    /// Enter, Ctrl-V, Ctrl-F, Ctrl-Y and Ctrl-O act on session ids only: a leftover
    /// line never becomes one, so those keys cannot touch it. Ctrl-X gets it apart.
    #[test]
    fn keys_for_sessions_never_get_a_leftover() {
        use super::super::leftovers::tests::{A, B, S, config, model};
        let dir = config();
        let mut m = model(dir.path(), true);
        m.sort = Sort::Size;
        let all: Vec<MatchedItem> = rows(&m, false).into_iter().map(matched).collect();
        let by_id = |id: &str| {
            all.iter()
                .find(|r| row_session_id(r).or_else(|| row_leftover_id(r)).as_deref() == Some(id))
                .unwrap()
        };
        assert_eq!(target(Some(by_id(A))), Target::Leftover);
        assert_eq!(row_session_id(by_id(A)), None);
        assert_eq!(target(Some(by_id(S))), Target::Session(S.to_string()));
        assert_eq!(target(None), Target::Nothing);

        let chosen = [by_id(A).clone(), by_id(S).clone(), by_id(B).clone()];
        let (sessions, leftovers) = picked_ids(&chosen);
        assert_eq!(sessions, [S]);
        assert_eq!(leftovers, [A, B]);
        // Only leftovers picked: nothing for Ctrl-O to mark.
        let (sessions, _) = picked_ids(&chosen[..1]);
        assert!(sessions.is_empty());
        // Picked more than once, apart (several messages of one session in content
        // mode): still one id each, in the order first picked.
        let twice = [&chosen[..], &chosen[..]].concat();
        let (sessions, leftovers) = picked_ids(&twice);
        assert_eq!(sessions, [S]);
        assert_eq!(leftovers, [A, B]);
    }

    #[test]
    fn keys_map_to_actions() {
        let accept = |k: Option<&str>| Event::Action(Action::Accept(k.map(String::from)));
        assert_eq!(act_of(&accept(None)), Act::Resume);
        // Enter closes skim this way when rows are selected.
        assert_eq!(act_of(&accept(Some(picked::PICKED))), Act::Delete);
        assert_eq!(act_of(&accept(Some("ctrl-f"))), Act::Fork);
        assert_eq!(act_of(&accept(Some("ctrl-y"))), Act::Copy);
        assert_eq!(act_of(&accept(Some("ctrl-x"))), Act::Delete);
        assert_eq!(act_of(&accept(Some("ctrl-t"))), Act::SwitchMode);
        assert_eq!(act_of(&accept(Some("ctrl-s"))), Act::Sort);
        assert_eq!(act_of(&accept(Some("ctrl-o"))), Act::Favorite);
        assert_eq!(act_of(&accept(Some("ctrl-v"))), Act::NewTab);
        assert_eq!(act_of(&accept(Some("alt-enter"))), Act::NewTab);
        assert_eq!(act_of(&accept(Some("ctrl-e"))), Act::Export);
        assert_eq!(act_of(&accept(Some("alt-r"))), Act::Renew);
        // skim knows every key name we bind.
        for (key, _) in KEY_BINDS {
            assert!(skim::binds::parse_key(key).is_ok(), "{key}");
        }
        assert!(binds(false, false).contains(&"ctrl-s:accept(ctrl-s)".to_string()));
        assert!(!binds(true, false).iter().any(|b| b.starts_with("ctrl-s")));
        // Ctrl-D stays skim's "quit": it must never be bound to delete.
        assert!(KEY_BINDS.iter().all(|(k, _)| *k != "ctrl-d"));
    }

    /// The actions skim runs for `key` with our binds on top of its own.
    fn bound(content: bool, header_first: bool, key: &str) -> Option<Vec<Action>> {
        let binds = binds(content, header_first);
        let map = skim::binds::parse_keymaps(binds.iter().map(String::as_str));
        map.get(&skim::binds::parse_key(key).unwrap()).cloned()
    }

    #[test]
    fn the_help_keys_close_skim_and_a_question_mark_types_once_a_query_exists() {
        let help = Event::Action(Action::Accept(Some(HELP.to_string())));
        assert_eq!(act_of(&help), Act::Help);
        for content in [false, true] {
            for key in ["f1", "ctrl-h"] {
                let want = Some(vec![Action::Accept(Some(HELP.to_string()))]);
                assert_eq!(bound(content, false, key), want, "{key}");
            }
            // The branches are parsed when they run: they must be real actions.
            let chain = |s: &str| skim::binds::parse_action_chain(s).unwrap();
            assert_eq!(chain("add-char(?)"), vec![Action::AddChar('?')]);
            // skim strips every `)` ending the argument, the else branch's too; it
            // parses `accept(help` as it does `accept(help)`.
            assert_eq!(chain("accept(help"), chain("accept(help)"));
            let q = Action::IfQueryNotEmpty("add-char(?)".into(), Some("accept(help".into()));
            assert_eq!(bound(content, false, "?"), Some(vec![q]));
            // Backspace keeps deleting.
            assert_eq!(
                bound(content, false, "bspace"),
                Some(vec![Action::BackwardDeleteChar])
            );
        }
    }

    #[test]
    fn the_hint_line_lists_the_common_keys_in_both_modes() {
        for l in [crate::i18n::Lang::Zh, crate::i18n::Lang::En] {
            for content in [false, true] {
                let keys = l.fuzzy_keys(content);
                assert!(!keys.contains('\n'), "one line: {keys}");
                for k in [
                    "Enter", "Ctrl-V", "Ctrl-T", "Ctrl-O", "Tab", "Ctrl-X", "?/F1", "Esc",
                ] {
                    assert!(keys.contains(k), "{k} in {keys}");
                }
                let (here, there) = if l == crate::i18n::Lang::Zh {
                    ("搜内容", "搜标题")
                } else {
                    ("text", "titles")
                };
                assert!(keys.contains(&format!("Ctrl-T {}", if content { there } else { here })));
            }
        }
        assert_eq!(
            crate::i18n::Lang::Zh.fuzzy_keys(false),
            "Enter 恢复  Ctrl-V 新标签  Ctrl-T 搜内容  Ctrl-O 收藏  Ctrl-R 改名  Tab 多选  Ctrl-X 删除  ?/F1 帮助  Esc 退出"
        );
        assert_eq!(
            crate::i18n::Lang::En.fuzzy_keys(true),
            "Enter resume  Ctrl-V tab  Ctrl-T titles  Ctrl-O fav  Ctrl-R rename  Tab select  Ctrl-X delete  ?/F1 help  Esc quit"
        );
    }

    #[test]
    fn typing_puts_the_cursor_on_the_first_match() {
        for content in [false, true] {
            for header_first in [false, true] {
                let first = Some(vec![Action::First]);
                assert_eq!(bound(content, header_first, "change"), first);
            }
        }
    }

    #[test]
    fn a_list_starting_with_a_header_puts_the_cursor_below_it() {
        // With a query, `ignore`; with none, the chain after it.
        let past = Action::IfQueryNotEmpty("ignore".into(), Some("first+down".into()));
        assert_eq!(bound(false, true, "result"), Some(vec![past]));
        // skim parses the branches only when it runs them: they must be real actions,
        // nothing, then the first row and one down.
        let chain = |s: &str| skim::binds::parse_action_chain(s).unwrap();
        assert_eq!(chain("ignore"), vec![Action::Ignore]);
        assert_eq!(chain("first+down"), vec![Action::First, Action::Down(1)]);
        // What the plain form would have meant: down whenever a query is typed.
        let plain = Action::IfQueryEmpty("first".into(), Some("down".into()));
        assert_eq!(chain("if-query-empty(first+down)"), vec![plain]);
        for content in [false, true] {
            for event in ["result", "load"] {
                assert_eq!(bound(content, false, event), None);
            }
        }
        assert_eq!(bound(false, true, "load"), None);

        let sessions = || {
            vec![
                session(1, "a", 10, "t"),
                session(2, "b", 20, "u"),
                session(3, "b", 30, "v"),
            ]
        };
        let mut m = model(sessions(), Sort::Time);
        assert!(starts_with_header(&rows(&m, false)));
        // Favorites get their own header, first.
        m.favorites.toggle(&[sessions()[1].id.clone()]);
        let items = rows(&m, false);
        assert!(starts_with_header(&items));
        let (l, one) = (lang(), lang().session_count(1));
        assert_eq!(
            shown(&items[0], 80),
            format!("╭─ {}  {one}", l.favorites_group())
        );
        // By size, or in one project, the list starts with a session.
        m.sort = Sort::Size;
        assert!(!starts_with_header(&rows(&m, false)));
        m.sort = Sort::Time;
        m.all = false;
        assert!(!starts_with_header(&rows(&m, false)));
        assert!(!starts_with_header(&[]));
    }

    fn session(n: u64, project: &str, size: u64, title: &str) -> Session {
        Session {
            id: format!("0123abcd-0000-4000-8000-{n:012}"),
            path: PathBuf::new(),
            project_dir: project.into(),
            // Recent: far from Claude Code's cleanup, so no row gets its mark.
            modified: SystemTime::now() - std::time::Duration::from_secs(n),
            size,
            extra: 0,
            title: title.into(),
            cwd: None,
            branch: None,
        }
    }

    fn model(sessions: Vec<Session>, sort: Sort) -> Model {
        Model {
            config: PathBuf::new(),
            cwd: PathBuf::new(),
            all: true,
            groups: crate::claude::session::group_by_project(sessions),
            running: Default::default(),
            sort,
            favorites: crate::favorites::Favorites::load(std::path::Path::new(
                "/nonexistent/cck/favorites.json",
            )),
            cleanup_days: 30,
            leftovers: Vec::new(),
            leftovers_unreadable: None,
            with_leftovers: false,
            filters: Default::default(),
        }
    }

    /// A row as the list shows it, `width` columns wide, with no match.
    fn shown(row: &Arc<dyn SkimItem>, width: usize) -> String {
        let ctx = DisplayContext {
            score: 0,
            matches: Matches::None,
            container_width: width,
            base_style: Style::default(),
            matched_style: Style::default(),
        };
        row.display(ctx)
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    #[test]
    fn a_session_near_cleanup_is_marked_and_the_mark_stays_in_sight() {
        let day = 86_400;
        let mut m = model(
            vec![
                session(day + 60, "shop-api", 1, "Fresh enough"),
                session(27 * day + 60, "shop-api", 1, "Idempotent order API"),
                session(40 * day, "shop-api", 1, "Long gone"),
            ],
            Sort::Size,
        );
        m.running.insert(session(27 * day + 60, "", 0, "").id);
        let rows = sized_rows(&m, false);
        let mark = lang().expiry_mark(3);
        assert!(!shown(&rows[0], 200).contains('⌛'));
        let line = shown(&rows[1], 200);
        assert!(
            line.ends_with(&format!("Idempotent order API  {mark}  ●")),
            "{line}"
        );
        // A narrow list cuts the title, not the mark.
        let line = shown(&rows[1], 50);
        assert!(line.ends_with(&format!("…  {mark}  ●")), "{line}");
        assert!(shown(&rows[2], 200).ends_with(&lang().expiry_mark(-10)));
    }

    #[test]
    fn by_size_a_running_session_shows_a_dot_and_its_title_gets_the_room() {
        let mut m = model(
            vec![
                session(1, "shop-api", 3 << 20, "Idempotent order API"),
                session(
                    2,
                    "web-console",
                    2 << 20,
                    "Server-side pagination for tables",
                ),
                session(3, "notes", 1 << 20, "Weekly report draft"),
            ],
            Sort::Size,
        );
        m.running.insert(session(1, "", 0, "").id);
        let rows = sized_rows(&m, false);
        let line = shown(&rows[0], 200);
        // The project column is as wide as "web-console", the longest name in it.
        assert!(
            line.ends_with("  shop-api     Idempotent order API  ●"),
            "{line}"
        );
        assert!(!line.contains(&running_mark()));
        // Typing the tag `is:run` finds it.
        assert!(rows[0].text().contains("is:run"));
        assert!(!shown(&rows[1], 200).contains('●'));
        assert!(!rows[1].text().contains("is:run"));

        // A narrow list cuts the title, not the dot.
        let line = shown(&rows[0], 50);
        assert!(line.ends_with("…  ●"), "{line}");
        assert!(line.width() <= 50, "{line}");

        // By time the mark keeps its word (rows[0] is the project header).
        m.sort = Sort::Time;
        let line = shown(&grouped_rows(&m, false)[1], 200);
        assert!(line.ends_with(&running_mark()), "{line}");
    }

    /// Columns skim counts in `s`, by its `char_display_width`: it cuts the end off a
    /// row it counts wider than the list.
    fn skim_width(s: &str) -> usize {
        s.chars()
            .map(|c| {
                if c == '\u{FE0F}' || unicode_display_width::is_double_width(c) {
                    2
                } else {
                    1
                }
            })
            .sum()
    }

    #[test]
    fn skim_keeps_the_running_mark_after_a_title_it_counts_wider() {
        // On screen "⚠️" takes two columns and "é" one; skim counts three and two.
        let titles = [
            "⚠\u{FE0F} ⚠\u{FE0F} ⚠\u{FE0F} Deploy failed on staging, rollback needed now",
            "Cafe\u{301} cre\u{300}me bru\u{302}le\u{301}e, a\u{301} la carte, and the rest",
        ];
        for title in titles {
            for (all, sort) in [
                (false, Sort::Size),
                (true, Sort::Size),
                (false, Sort::Time),
                (true, Sort::Time),
            ] {
                let mut m = model(vec![session(1, "p", 1, title)], sort);
                m.all = all;
                m.running.insert(session(1, "", 0, "").id);
                let mark = if sort == Sort::Size {
                    RUNNING_DOT.to_string()
                } else {
                    running_mark()
                };
                let items = rows(&m, false);
                let row = items.iter().find(|row| !is_header(row)).unwrap();
                // From the narrowest list that has room for the mark in every case.
                for width in [45, 60, 80] {
                    let line = shown(row, width);
                    assert!(skim_width(&line) <= width, "{width}: {line:?}");
                    assert!(line.ends_with(&mark), "{width}: {line:?}");
                    assert!(line.contains('…'), "{width}: {line:?}");
                }
            }
        }
    }

    #[test]
    fn a_match_cut_off_with_the_title_colors_the_ellipsis() {
        let m = model(
            vec![session(
                1,
                "shop-api",
                1,
                "Server-side pagination for tables",
            )],
            Sort::Size,
        );
        let row = &sized_rows(&m, false)[0];
        let text = row.text().into_owned();
        let at = |word: &str| text[..text.find(word).unwrap()].chars().count();
        let cyan = Style::default().fg(Color::Cyan);
        let ellipsis = |matches: Matches, width: usize| -> Option<Style> {
            let ctx = DisplayContext {
                score: 0,
                matches,
                container_width: width,
                base_style: Style::default(),
                matched_style: cyan,
            };
            let line = row.display(ctx);
            let cut = line
                .spans
                .iter()
                .find(|s| s.content == "…")
                .map(|s| s.style);
            assert!(line.width() <= width);
            cut
        };
        let (server, tables) = (at("Server"), at("tables"));
        // 60 columns show "Server-side pagina…": "tables" is cut off.
        assert_eq!(
            ellipsis(Matches::CharRange(tables, tables + 6), 60),
            Some(cyan)
        );
        assert_eq!(
            ellipsis(Matches::CharIndices(vec![tables + 2]), 60),
            Some(cyan)
        );
        // A match still in sight leaves the ellipsis plain.
        let plain = Some(Style::default());
        assert_eq!(ellipsis(Matches::CharRange(server, server + 6), 60), plain);
        assert_eq!(ellipsis(Matches::None, 60), plain);
        // Nothing cut, no ellipsis.
        assert_eq!(ellipsis(Matches::CharRange(tables, tables + 6), 200), None);
    }

    #[test]
    fn matched_in_reads_every_kind_of_match() {
        let text = "幂等键 key";
        assert!(matched_in(&Matches::CharIndices(vec![1, 5]), text, 5..7));
        assert!(!matched_in(&Matches::CharIndices(vec![1]), text, 2..7));
        assert!(matched_in(&Matches::CharRange(3, 6), text, 5..7));
        assert!(!matched_in(&Matches::CharRange(0, 2), text, 2..7));
        // "键" is bytes 6..9 and char 2.
        assert!(matched_in(&Matches::ByteRange(6, 9), text, 2..3));
        assert!(!matched_in(&Matches::ByteRange(0, 6), text, 2..3));
        // A byte offset inside a char is no match, not a panic.
        assert!(!matched_in(&Matches::ByteRange(1, 7), text, 0..9));
        assert!(!matched_in(&Matches::None, text, 0..9));
    }

    #[test]
    fn the_project_column_is_at_most_sixteen_wide() {
        let m = model(
            vec![
                session(1, "a-very-long-project-name-here", 1, "t"),
                session(2, "x", 1, "u"),
            ],
            Sort::Size,
        );
        let line = shown(&sized_rows(&m, false)[1], 200);
        let pad = " ".repeat(PROJECT_WIDTH - 1);
        assert!(line.ends_with(&format!("  x{pad}  u")), "{line:?}");
    }

    #[test]
    fn project_headers_cannot_be_selected() {
        let header = HeaderRow {
            label: "~/code/shop-api".into(),
            count: "3 sessions".into(),
            color: true,
        };
        // skim's Tab, toggle-all and select-all skip disabled rows.
        assert!(header.disabled());
    }

    #[test]
    fn typing_hides_project_headers() {
        let mut m = model(
            vec![
                session(1, "shop-api", 10, "Idempotent order API"),
                session(2, "shop-api-v2", 20, "Debug Redis lock timeouts"),
                session(3, "web-console", 30, "Dark theme colors"),
            ],
            Sort::Time,
        );
        m.favorites.toggle(&[session(3, "", 0, "").id]);
        let items = rows(&m, false);
        // Favorites, shop-api and shop-api-v2: web-console's only session is a favorite.
        assert_eq!(items.iter().filter(|row| is_header(row)).count(), 3);
        // The engines skim builds for the title list.
        let options = SkimOptionsBuilder::default().build().unwrap();
        let engines = skim::matcher::Matcher::create_engine_factory(&options);
        let found = |query: &str| -> Vec<&Arc<dyn SkimItem>> {
            let engine = engines.create_engine(query);
            items
                .iter()
                .filter(|row| engine.match_item(row.as_ref()).is_some())
                .collect()
        };
        // Nothing typed: every row, headers too.
        assert_eq!(found("").len(), items.len());
        // A project's name, exactly or not, the favorites word, a word that must not
        // appear: sessions only.
        for (query, sessions) in [
            ("shop", 2),
            ("'shop-api", 2),
            ("'shop-api-v2", 1),
            ("'is:fav", 1),
            ("'p:shop", 2),
            ("!is:fav", 2),
            ("!dark", 2),
        ] {
            let found = found(query);
            assert!(!found.iter().any(|row| is_header(row)), "{query}");
            assert_eq!(found.len(), sessions, "{query}");
        }
        // Words only a header had, such as its count, now find nothing. Each word exact,
        // because the hidden tags give a fuzzy "1 session" letters to string together.
        let count: Vec<String> = lang()
            .session_count(1)
            .split_whitespace()
            .map(|word| format!("'{word}"))
            .collect();
        assert!(found(&count.join(" ")).is_empty());
    }

    #[test]
    fn rows_carry_hidden_filter_tags() {
        let day = 86_400;
        let old = Session {
            branch: Some("feat/pay".into()),
            ..session(27 * day + 60, "shop-api", 1, "Idempotent order API")
        };
        let mut m = model(vec![old.clone()], Sort::Time);
        m.favorites.toggle(std::slice::from_ref(&old.id));
        m.running.insert(old.id.clone());
        let items = rows(&m, false);
        let row = items.last().unwrap();
        let text = row.text().to_string();
        let tags = ["is:fav", "is:run", "is:due", "p:shop-api", "b:feat/pay"];
        // Not displayed, and a match inside the tags leaves the displayed row intact.
        let plain = shown(row, 200);
        for tag in tags {
            assert!(text.contains(tag), "{tag} in {text}");
            assert!(!plain.contains(tag), "{tag} in {plain}");
        }
        let cyan = ratatui::style::Color::Cyan;
        let hidden_at = text.chars().count() - 3;
        let title_at = text.chars().position(|c| c == 'I').unwrap();
        let ctx = DisplayContext {
            score: 0,
            matches: Matches::CharIndices(vec![title_at, hidden_at]),
            container_width: 200,
            base_style: Style::default(),
            matched_style: Style::default().fg(cyan),
        };
        let line = row.display(ctx);
        let content: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(content, plain);
        let lit: String = line
            .spans
            .iter()
            .filter(|s| s.style.fg == Some(cyan))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(lit, "I");
    }

    #[test]
    fn tags_filter_live() {
        let day = 86_400;
        let fav = session(10, "shop-api", 1, "Idempotent order API");
        let run = Session {
            branch: Some("main".into()),
            ..session(20, "web-console", 1, "Dark theme")
        };
        let due = session(27 * day, "blog", 1, "Old notes");
        let mut m = model(vec![fav.clone(), run.clone(), due], Sort::Time);
        m.favorites.toggle(std::slice::from_ref(&fav.id));
        m.running.insert(run.id.clone());
        let items = rows(&m, false);
        let options = SkimOptionsBuilder::default().build().unwrap();
        let engines = skim::matcher::Matcher::create_engine_factory(&options);
        let found = |query: &str| -> Vec<String> {
            let engine = engines.create_engine(query);
            items
                .iter()
                .filter(|r| !is_header(r) && engine.match_item(r.as_ref()).is_some())
                .map(|r| r.text().to_string())
                .collect()
        };
        assert_eq!(found("'is:fav").len(), 1);
        assert_eq!(found("!is:run").len(), 2);
        assert_eq!(found("'is:due | 'is:fav").len(), 2);
        assert_eq!(found("'p:shop").len(), 1);
        assert_eq!(found("'b:main").len(), 1);
        assert!(found("'b:main")[0].contains("Dark theme"));
    }

    #[test]
    fn ctrl_a_toggles_every_row_shown() {
        for content in [false, true] {
            assert_eq!(
                bound(content, false, "ctrl-a"),
                Some(vec![Action::ToggleAll])
            );
        }
        // Not one of the keys that close the finder: the list stays open.
        assert!(KEY_BINDS.iter().all(|(k, _)| *k != "ctrl-a"));
    }

    #[test]
    fn range_keys_select_and_the_preview_scrolls_with_alt() {
        for content in [false, true] {
            for (key, acts) in [
                ("alt-up", vec![Action::PreviewUp(1)]),
                ("alt-down", vec![Action::PreviewDown(1)]),
            ] {
                assert_eq!(bound(content, false, key), Some(acts), "{key}");
            }
        }
        // Each key bound once: no string binding and no closing key takes another's
        // key, nor Ctrl-L, which `range::install` binds after the options are built.
        let keys: Vec<String> = binds(false, true)
            .iter()
            .map(|b| b.split(':').next().unwrap().to_string())
            .chain([range::RANGE_KEY.to_string()])
            .chain(range::SHIFT_KEYS.map(String::from))
            .collect();
        let parsed: HashSet<String> = keys
            .iter()
            .map(|k| format!("{:?}", skim::binds::parse_key(k).unwrap()))
            .collect();
        assert_eq!(parsed.len(), keys.len(), "{keys:?}");
    }

    /// The leftover rows of the fixture in `leftovers::tests`, by size, all projects.
    fn leftover_rows(m: &mut Model) -> Vec<Arc<dyn SkimItem>> {
        m.sort = Sort::Size;
        rows(m, false)
            .into_iter()
            .filter(|r| (**r).as_any().is::<LeftoverRow>())
            .collect()
    }

    fn leftover_id(row: &Arc<dyn SkimItem>) -> &str {
        &(**row).as_any().downcast_ref::<LeftoverRow>().unwrap().id
    }

    /// By size, leftovers and sessions share the project column: as wide as the longest
    /// name among both (at most 16), so the rows line up.
    #[test]
    fn leftovers_share_the_project_column_with_sessions() {
        use super::super::leftovers::tests::{S, config, model};
        let dir = config();
        let mut m = model(dir.path(), true);
        let leftovers = leftover_rows(&mut m);
        let session_label = project_label(&m.groups[0]);
        let width = m
            .leftovers
            .iter()
            .map(|i| project_tail(i.project_label()).width())
            .chain([project_tail(&session_label).width()])
            .max()
            .unwrap();
        // A leftover's project ("/w/other") is longer than the session's.
        assert!(width > project_tail(&session_label).width());
        let column = |label: &str| pad_right(&project_tail(label), width);

        let rows = rows(&m, false);
        let session = rows
            .iter()
            .find(|r| (***r).as_any().is::<SessionRow>())
            .unwrap();
        let line = shown(session, 200);
        let expect = format!("{}  {}  ", &S[..8], column(&session_label));
        assert!(line.contains(&expect), "{line:?} lacks {expect:?}");
        assert_eq!(leftovers.len(), 3);
        for row in &leftovers {
            let item = m.leftovers.iter().find(|i| i.id() == leftover_id(row));
            let label = item.unwrap().project_label();
            let line = shown(row, 200);
            let tag = lang().leftover_tag();
            let expect = format!("{}  {}  {tag}", &leftover_id(row)[..8], column(label));
            assert!(line.contains(&expect), "{line:?} lacks {expect:?}");
        }
    }

    #[test]
    fn a_match_cut_off_with_a_leftover_title_colors_the_ellipsis() {
        use super::super::leftovers::tests::{A, config, model};
        let dir = config();
        let mut m = model(dir.path(), true);
        let rows = leftover_rows(&mut m);
        let row = rows.iter().find(|r| leftover_id(r) == A).unwrap();
        let fit = (**row).as_any().downcast_ref::<LeftoverRow>().unwrap();
        let text = row.text().into_owned();
        let at = |word: &str| text[..text.find(word).unwrap()].chars().count();
        // Three columns short of the whole title: "fix the login b…".
        let width = text.chars().take(fit.fit_chars).collect::<String>().width() - 3;
        let cyan = Style::default().fg(Color::Cyan);
        let ellipsis = |matches: Matches, width: usize| -> Option<Style> {
            let ctx = DisplayContext {
                score: 0,
                matches,
                container_width: width,
                base_style: Style::default(),
                matched_style: cyan,
            };
            let line = row.display(ctx);
            let cut = line.spans.iter().position(|s| s.content == "…")?;
            // The title through the ellipsis fits; the note after it may run over.
            let used: usize = line.spans[..=cut].iter().map(|s| s.width()).sum();
            assert!(used <= width, "{used} > {width}");
            Some(line.spans[cut].style)
        };
        let (fix, bug) = (at("fix the"), at("bug"));
        assert_eq!(
            ellipsis(Matches::CharRange(bug, bug + 3), width),
            Some(cyan)
        );
        assert_eq!(
            ellipsis(Matches::CharIndices(vec![bug + 1]), width),
            Some(cyan)
        );
        // A match still in sight leaves it plain; nothing cut, no ellipsis.
        let plain = Some(Style::default());
        assert_eq!(ellipsis(Matches::CharRange(fix, fix + 3), width), plain);
        assert_eq!(ellipsis(Matches::None, width), plain);
        assert_eq!(ellipsis(Matches::CharRange(bug, bug + 3), 400), None);
    }

    /// Tab and Ctrl-A (toggle-all) skip only disabled rows: leftovers can be picked.
    #[test]
    fn leftover_rows_can_be_selected() {
        use super::super::leftovers::tests::{config, model};
        let dir = config();
        let mut m = model(dir.path(), true);
        let rows = leftover_rows(&mut m);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| !r.disabled()));
    }
}
