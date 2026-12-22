//! The help page of the session finder: the keys and the search syntax on a full
//! screen of their own, shown while skim is closed (as the delete question is), so
//! the finder comes back as it was left. Scrolls with the arrows, j/k, PgUp/PgDn,
//! Space, g/G and Home/End; q or Esc go back.

use crate::i18n::{Lang, lang};
use crate::text::{char_width, str_width, truncate};
use anyhow::Result;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::io::{self, BufWriter, Stderr};

/// What a key asks of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Lines(isize),
    /// Whole pages (a page is the view's height less one line of overlap).
    Pages(isize),
    Top,
    Bottom,
    Quit,
}

/// The command a key stands for, if any.
pub fn cmd_of(key: &KeyEvent) -> Option<Cmd> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c' | 'g' | 'd') => Some(Cmd::Quit),
            KeyCode::Char('n') => Some(Cmd::Lines(1)),
            KeyCode::Char('p') => Some(Cmd::Lines(-1)),
            _ => None,
        };
    }
    Some(match key.code {
        KeyCode::Char('q') | KeyCode::Esc => Cmd::Quit,
        KeyCode::Up | KeyCode::Char('k') => Cmd::Lines(-1),
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Enter => Cmd::Lines(1),
        KeyCode::PageUp | KeyCode::Char('b') => Cmd::Pages(-1),
        KeyCode::PageDown | KeyCode::Char(' ' | 'f') => Cmd::Pages(1),
        KeyCode::Home | KeyCode::Char('g') => Cmd::Top,
        KeyCode::End | KeyCode::Char('G') => Cmd::Bottom,
        _ => return None,
    })
}

/// The largest first line shown: the last line of the text at the bottom of the view.
pub fn max_offset(total: usize, height: usize) -> usize {
    total.saturating_sub(height)
}

/// The first line shown after `cmd`, from `offset`, in `total` lines viewed through
/// `height` lines. Never past either end.
pub fn scroll(offset: usize, cmd: Cmd, total: usize, height: usize) -> usize {
    let max = max_offset(total, height);
    let by = |n: isize| offset.saturating_add_signed(n).min(max);
    match cmd {
        Cmd::Lines(n) => by(n),
        Cmd::Pages(n) => by(n * height.saturating_sub(1).max(1) as isize),
        Cmd::Top => 0,
        Cmd::Bottom => max,
        Cmd::Quit => offset.min(max),
    }
}

/// A line of the page text, in the width it will be drawn in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub heading: bool,
}

/// `text` laid out to `width` columns: a line starting with `## ` is a heading; a
/// longer line is broken at spaces (or between characters, where a word is too long
/// or has none, as in Chinese), the pieces indented as the line is.
pub fn layout(text: &str, width: usize) -> Vec<Row> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            rows.push(Row {
                text: truncate(h, width),
                heading: true,
            });
            continue;
        }
        wrap(line, width, &mut rows);
    }
    rows
}

/// One line being filled.
struct Filler<'a> {
    rows: &'a mut Vec<Row>,
    width: usize,
    hang: usize,
    cur: String,
    cur_w: usize,
    has_text: bool,
}

impl Filler<'_> {
    fn flush(&mut self) {
        self.rows.push(Row {
            text: self.cur.trim_end().to_string(),
            heading: false,
        });
        self.cur = " ".repeat(self.hang);
        self.cur_w = self.hang;
        self.has_text = false;
    }

    fn push(&mut self, c: char) {
        if c == ' ' && !self.has_text {
            return; // no space at the start of a continuation line
        }
        let cw = char_width(c);
        if self.cur_w + cw > self.width && self.has_text {
            self.flush();
            if c == ' ' {
                return;
            }
        }
        self.cur.push(c);
        self.cur_w += cw;
        self.has_text |= c != ' ';
    }
}

fn wrap(line: &str, width: usize, rows: &mut Vec<Row>) {
    let body = line.trim_start_matches(' ');
    let indent = (line.len() - body.len()).min(width / 2);
    let hang = hang_of(line).min(width / 2);
    let mut f = Filler {
        rows,
        width,
        hang,
        cur: " ".repeat(indent),
        cur_w: indent,
        has_text: false,
    };
    for token in tokens(body) {
        // A word moves to the next line whole, if it fits there; else it is cut.
        if f.has_text
            && f.cur_w + str_width(token.trim_end()) > width
            && str_width(token.trim_end()) <= width - hang
        {
            f.flush();
        }
        for c in token.chars() {
            f.push(c);
        }
    }
    f.flush_last();
}

impl Filler<'_> {
    fn flush_last(&mut self) {
        self.rows.push(Row {
            text: self.cur.trim_end().to_string(),
            heading: false,
        });
    }
}

/// Columns the continuation lines of `line` are indented by: under its text, which
/// starts after the run of spaces that follows a first word of up to 24 columns
/// (`Ctrl-T  text`). Lines that do not look like that hang at their own indent.
fn hang_of(line: &str) -> usize {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let body = &line[indent..];
    if let Some(i) = body.find("  ") {
        let rest = body[i..].trim_start_matches(' ');
        let col = indent + str_width(&body[..i]) + (body.len() - i - rest.len());
        if !rest.is_empty() && str_width(&body[..i]) <= 24 && indent == 2 {
            return col;
        }
    }
    indent
}

/// Pieces of `body` to break between: words with the spaces after them.
fn tokens(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (i, c) in body.char_indices() {
        if c == ' ' {
            in_space = true;
        } else if in_space {
            out.push(&body[start..i]);
            start = i;
            in_space = false;
        }
    }
    if start < body.len() {
        out.push(&body[start..]);
    }
    out
}

/// The bottom line: the keys of the page, and where the view is. Cut to `width`.
pub fn footer(lang: Lang, offset: usize, total: usize, height: usize, width: usize) -> String {
    let last = (offset + height).min(total);
    let pos = format!("{last}/{total}");
    let keys = match lang {
        Lang::Zh => "q/Esc 返回  ↑↓/j/k 滚动  PgUp/PgDn/空格 翻页  g/G 首尾",
        Lang::En => "q/Esc back  ↑↓/j/k scroll  PgUp/PgDn/Space page  g/G top/end",
    };
    let full = format!("{keys}  {pos}");
    if str_width(&full) <= width {
        full
    } else {
        truncate(keys, width)
    }
}

/// Puts the terminal back when the page is left, however it is left.
struct Screen {
    term: Terminal<CrosstermBackend<BufWriter<Stderr>>>,
}

impl Screen {
    fn enter() -> Result<Screen> {
        enable_raw_mode()?;
        let mut out = BufWriter::new(io::stderr());
        if let Err(e) = execute!(out, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(e.into());
        }
        match Terminal::new(CrosstermBackend::new(out)) {
            Ok(term) => Ok(Screen { term }),
            Err(e) => {
                let _ = execute!(io::stderr(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(e.into())
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(self.term.backend_mut(), LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

/// Shows the help page until q or Esc.
pub fn show() -> Result<()> {
    let l = lang();
    let text = l.help_page();
    let mut screen = Screen::enter()?;
    let mut offset = 0usize;
    loop {
        let area = screen.term.size()?;
        let (w, h) = (usize::from(area.width), usize::from(area.height));
        let body_h = h.saturating_sub(1).max(1);
        let rows = layout(text, w);
        offset = offset.min(max_offset(rows.len(), body_h));
        screen.term.draw(|f| {
            let lines: Vec<Line> = rows
                .iter()
                .skip(offset)
                .take(body_h)
                .map(|r| {
                    if r.heading {
                        Line::from(Span::styled(
                            r.text.clone(),
                            Style::default().add_modifier(Modifier::BOLD),
                        ))
                    } else {
                        Line::from(r.text.clone())
                    }
                })
                .collect();
            f.render_widget(Paragraph::new(lines), f.area());
            let bar = footer(l, offset, rows.len(), body_h, w);
            f.render_widget(
                Paragraph::new(Span::styled(
                    bar,
                    Style::default().add_modifier(Modifier::REVERSED),
                )),
                Rect::new(0, area.height.saturating_sub(1), area.width, 1),
            );
        })?;
        // Anything but a key (a resize) lays the page out again.
        if let Event::Key(key) = event::read()? {
            match cmd_of(&key) {
                Some(Cmd::Quit) => return Ok(()),
                Some(cmd) => offset = scroll(offset, cmd, rows.len(), body_h),
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        // 10 lines through a 4-line view: the first line shown is 0..=6.
        assert_eq!(max_offset(10, 4), 6);
        assert_eq!(scroll(0, Cmd::Lines(-1), 10, 4), 0);
        assert_eq!(scroll(5, Cmd::Lines(1), 10, 4), 6);
        assert_eq!(scroll(6, Cmd::Lines(1), 10, 4), 6);
        assert_eq!(scroll(0, Cmd::Pages(1), 10, 4), 3);
        assert_eq!(scroll(5, Cmd::Pages(1), 10, 4), 6);
        assert_eq!(scroll(2, Cmd::Pages(-1), 10, 4), 0);
        assert_eq!(scroll(3, Cmd::Top, 10, 4), 0);
        assert_eq!(scroll(3, Cmd::Bottom, 10, 4), 6);
    }

    #[test]
    fn a_text_shorter_than_the_view_does_not_scroll() {
        assert_eq!(max_offset(3, 10), 0);
        for cmd in [Cmd::Lines(1), Cmd::Pages(1), Cmd::Bottom, Cmd::Lines(-1)] {
            assert_eq!(scroll(0, cmd, 3, 10), 0);
        }
        // A view of one line still pages by one line.
        assert_eq!(scroll(0, Cmd::Pages(1), 5, 1), 1);
        // The window shrank below the offset.
        assert_eq!(scroll(9, Cmd::Quit, 10, 4), 6);
    }

    #[test]
    fn keys_map_to_commands() {
        assert_eq!(cmd_of(&key(KeyCode::Char('q'))), Some(Cmd::Quit));
        assert_eq!(cmd_of(&key(KeyCode::Esc)), Some(Cmd::Quit));
        assert_eq!(cmd_of(&key(KeyCode::Char('j'))), Some(Cmd::Lines(1)));
        assert_eq!(cmd_of(&key(KeyCode::Down)), Some(Cmd::Lines(1)));
        assert_eq!(cmd_of(&key(KeyCode::Char('k'))), Some(Cmd::Lines(-1)));
        assert_eq!(cmd_of(&key(KeyCode::Up)), Some(Cmd::Lines(-1)));
        assert_eq!(cmd_of(&key(KeyCode::PageUp)), Some(Cmd::Pages(-1)));
        assert_eq!(cmd_of(&key(KeyCode::PageDown)), Some(Cmd::Pages(1)));
        assert_eq!(cmd_of(&key(KeyCode::Char(' '))), Some(Cmd::Pages(1)));
        assert_eq!(cmd_of(&key(KeyCode::Char('g'))), Some(Cmd::Top));
        assert_eq!(cmd_of(&key(KeyCode::Home)), Some(Cmd::Top));
        assert_eq!(cmd_of(&key(KeyCode::Char('G'))), Some(Cmd::Bottom));
        assert_eq!(cmd_of(&key(KeyCode::End)), Some(Cmd::Bottom));
        assert_eq!(cmd_of(&key(KeyCode::Char('x'))), None);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(cmd_of(&ctrl_c), Some(Cmd::Quit));
    }

    #[test]
    fn rows_fit_the_width_in_both_languages() {
        for l in [Lang::Zh, Lang::En] {
            for width in [4, 8, 20, 33, 40, 80, 200] {
                for row in layout(l.help_page(), width) {
                    assert!(
                        str_width(&row.text) <= width,
                        "{l:?} width {width}: {:?} is {}",
                        row.text,
                        str_width(&row.text)
                    );
                }
            }
        }
    }

    #[test]
    fn wrapping_keeps_every_character() {
        // Nothing but the spaces at the breaks is lost, also in Chinese.
        for l in [Lang::Zh, Lang::En] {
            let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            let src: String = l
                .help_page()
                .lines()
                .filter(|x| !x.starts_with("## "))
                .map(strip)
                .collect();
            for width in [12, 30, 80] {
                let out: String = layout(l.help_page(), width)
                    .iter()
                    .filter(|r| !r.heading)
                    .map(|r| strip(&r.text))
                    .collect();
                assert_eq!(out, src, "{l:?} width {width}");
            }
        }
    }

    #[test]
    fn a_long_line_hangs_under_its_text() {
        let rows = layout("  Ctrl-T  aaaa bbbb cccc dddd", 20);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts[0], "  Ctrl-T  aaaa bbbb");
        assert!(texts[1].starts_with("          cccc"), "{texts:?}");
    }

    #[test]
    fn the_page_has_every_group() {
        for (l, groups) in [
            (
                Lang::Zh,
                [
                    "打开",
                    "搜索与过滤",
                    "排序",
                    "收藏与清理提醒",
                    "改名",
                    "续期",
                    "选择",
                    "删除",
                    "导出",
                    "预览栏",
                    "帮助",
                    "退出",
                ],
            ),
            (
                Lang::En,
                [
                    "Open",
                    "Search and filter",
                    "Sort",
                    "Favorites and cleanup",
                    "Rename",
                    "Renew",
                    "Select",
                    "Delete",
                    "Export",
                    "Preview pane",
                    "Help",
                    "Quit",
                ],
            ),
        ] {
            let rows = layout(l.help_page(), 100);
            let headings: Vec<&str> = rows
                .iter()
                .filter(|r| r.heading)
                .map(|r| r.text.as_str())
                .collect();
            assert_eq!(headings, groups, "{l:?}");
        }
    }

    #[test]
    fn the_footer_fits_a_narrow_window() {
        for l in [Lang::Zh, Lang::En] {
            for width in [1, 5, 10, 30, 60, 120] {
                assert!(str_width(&footer(l, 0, 50, 20, width)) <= width);
            }
        }
        assert!(footer(Lang::En, 0, 50, 20, 120).ends_with("20/50"));
        assert!(footer(Lang::Zh, 0, 50, 20, 14).starts_with("q/Esc 返回"));
    }
}
