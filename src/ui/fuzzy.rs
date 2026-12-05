//! Fuzzy finder UI built on skim: type to search, Tab to multi-select, preview pane
//! with the first messages of the highlighted session.

use super::theme::{self, Seg};
use super::{
    Model, Outcome, confirm_and_delete, display_title, no_color_unset, project_label, prompt,
    running_mark,
};
use crate::claude::parse::{Role, preview_messages};
use crate::claude::session::Session;
use crate::i18n::lang;
use crate::text::{human_size, pad_left, short_time, truncate};
use anyhow::{Result, anyhow};
use chrono::{DateTime, Local};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use skim::prelude::*;
use skim::tui::options::TuiLayout;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

/// A project header line in `--all-projects` mode. Selecting it does nothing.
struct HeaderRow {
    /// Searched text: project label and session count.
    text: String,
    label: String,
    count: String,
    /// False when `NO_COLOR` is set.
    color: bool,
}

impl SkimItem for HeaderRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn display(&self, _ctx: DisplayContext) -> Line<'_> {
        if self.color {
            theme::group_line(&self.label, &self.count)
        } else {
            Line::from(format!("╭─ {}  {}", self.label, self.count))
        }
    }

    fn preview(&self, _ctx: PreviewContext) -> ItemPreview {
        ItemPreview::Text(lang().preview_group_row().to_string())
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
    title: String,
    project: String,
    /// Char ranges of the columns in `text`, styled by the theme.
    segs: Vec<(usize, usize, Seg)>,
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
        let base = ctx.base_style;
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
        if self.tree {
            line.spans.insert(0, theme::row_prefix());
        }
        line
    }

    fn preview(&self, _ctx: PreviewContext) -> ItemPreview {
        if self.color {
            ItemPreview::AnsiText(self.preview_text())
        } else {
            ItemPreview::Text(strip_ansi(&self.preview_text()))
        }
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
            out += &format!(
                "\x1b[{dim}m{}\x1b[0m  {t}   \x1b[{dim}m{}\x1b[0m  {}\n",
                l.preview_modified(),
                l.preview_size(),
                human_size(meta.len())
            );
        }
        out += &format!(
            "\x1b[{dim}m{}\x1b[0m  {}\n",
            l.preview_project(),
            self.project
        );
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

/// Applies `f` to the style of the characters in `start..end` (char indices), splitting
/// spans at the range edges. Text is unchanged.
fn restyle_chars<'a>(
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

/// Removes SGR color sequences (`ESC [ ... m`), for `NO_COLOR`.
fn strip_ansi(s: &str) -> String {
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
fn take_chars(line: Line<'_>, n: usize) -> Line<'_> {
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

fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

pub fn run(model: &mut Model) -> Result<()> {
    let l = lang();
    let color = no_color_unset();
    loop {
        if model.total() == 0 {
            println!("{}", l.no_sessions_left());
            return Ok(());
        }
        let header = theme::header(&model.scope_label(), &model.counts_label(), l.fuzzy_keys());
        let mut builder = SkimOptionsBuilder::default();
        builder
            .multi(true)
            .no_sort(true) // keep project groups and recency order while filtering
            .layout(TuiLayout::Reverse)
            .height("100%")
            .prompt(theme::prompt(l.search_prompt()))
            .header(if color { header } else { strip_ansi(&header) })
            .selector_icon(theme::POINTER)
            .multi_select_icon(theme::MARKER)
            .separator(theme::SEPARATOR)
            .color(if color { theme::SKIM_COLOR } else { "bw" })
            .preview("")
            .preview_window("right:50%:wrap");
        let options = builder.build().map_err(|e| anyhow!("skim options: {e}"))?;

        let (tx, rx): (SkimItemSender, SkimItemReceiver) = unbounded();
        tx.send(rows(model, color))
            .map_err(|e| anyhow!("skim send: {e}"))?;
        drop(tx);

        let output = Skim::run_with(options, Some(rx)).map_err(|e| anyhow!("skim: {e}"))?;
        if output.is_abort {
            return Ok(());
        }
        // Enter without Tab-selecting anything means "the highlighted line".
        let mut chosen = output.selected_items;
        if chosen.is_empty() {
            chosen.extend(output.current);
        }
        let ids: Vec<String> = chosen
            .iter()
            .filter_map(|m| m.downcast_item::<SessionRow>())
            .map(|r| r.id.clone())
            .collect();
        if ids.is_empty() {
            continue; // only group headers were picked
        }
        let picked: Vec<&Session> = model
            .groups
            .iter()
            .flat_map(|g| &g.sessions)
            .filter(|s| ids.contains(&s.id))
            .collect();

        match confirm_and_delete(model, &picked)? {
            Outcome::Quit => return Ok(()),
            Outcome::Unchanged | Outcome::Deleted => {}
        }
        match prompt(l.return_prompt())? {
            None => return Ok(()),
            Some(a) if a.trim().eq_ignore_ascii_case("q") => return Ok(()),
            Some(_) => model.reload()?,
        }
    }
}

fn rows(model: &Model, color: bool) -> Vec<Arc<dyn SkimItem>> {
    let l = lang();
    let mut rows: Vec<Arc<dyn SkimItem>> = Vec::new();
    for g in &model.groups {
        let project = project_label(g);
        if model.all {
            let count = l.session_count(g.sessions.len());
            rows.push(Arc::new(HeaderRow {
                text: format!("{project}  {count}"),
                label: project.clone(),
                count,
                color,
            }));
        }
        for s in &g.sessions {
            let mut row = RowText::default();
            row.push(&short_time(s.modified), Seg::Time);
            row.push(&pad_left(&human_size(s.size), 6), Seg::Size(s.size));
            row.push(&s.id[..8], Seg::Id);
            row.push(&truncate(display_title(s), 200), Seg::Title);
            if model.is_running(s) {
                row.push(&running_mark(), Seg::Mark);
            }
            let shown = row.chars;
            // In all-projects mode the project name is appended so it can be searched;
            // `display` hides it.
            if model.all {
                row.push(&project, Seg::Title);
            }
            rows.push(Arc::new(SessionRow {
                id: s.id.clone(),
                text: row.text,
                shown,
                path: s.path.clone(),
                title: display_title(s).to_string(),
                project: project.clone(),
                segs: row.segs,
                color,
                tree: model.all,
            }));
        }
    }
    rows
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
        if !self.text.is_empty() {
            self.text.push_str("  ");
            self.chars += 2;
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
    fn running_mark_is_red_but_matches_stay_highlighted() {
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
    fn strip_ansi_removes_colors_only() {
        assert_eq!(
            strip_ansi("\x1b[1;38;5;212m 所有 \x1b[0m x\ny"),
            " 所有  x\ny"
        );
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn take_chars_keeps_styles_and_cuts_inside_a_span() {
        let red = Style::default().fg(Color::Red);
        let line = Line::from(vec![
            Span::raw("ab"),
            Span::styled("运行中", red),
            Span::raw("xy"),
        ]);
        let cut = take_chars(line.clone(), 4);
        let text: String = cut.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "ab运行");
        assert_eq!(cut.spans[1].style, red);
        assert_eq!(take_chars(line.clone(), 0).spans.len(), 0);
        assert_eq!(take_chars(line, 99).spans.len(), 3);
    }
}
