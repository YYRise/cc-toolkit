//! Look of the fuzzy finder: colored columns, project names as pills, and tree lines
//! joining each project to its sessions. 256-color palette, readable on dark and light
//! terminal backgrounds (text that must stay legible uses the terminal's own colors).

use crate::claude::jobs::State;
use crate::claude::parse::Role;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// A column of a session row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seg {
    Time,
    Size(u64),
    Id,
    /// Project name, in the by-size list and the favorites block.
    Project,
    /// The ★ before a favorite's title.
    Favorite,
    /// Secondary text, e.g. the project after a favorite's title.
    Note,
    Title,
    Mark,
    /// The "leftover" tag of a session whose transcript is gone.
    Leftover,
    /// `⌛3d` after a session Claude Code's cleanup may delete soon.
    Expiry,
}

const PINK: u8 = 212;
const MUTED: u8 = 103;
const LINE: u8 = 60;
const MB: u64 = 1024 * 1024;

fn fg(c: u8) -> Style {
    Style::default().fg(Color::Indexed(c))
}

/// skim `--color` spec.
pub const SKIM_COLOR: &str = "dark,matched:222,matched_bg:-1,current_match:222:bold,\
     current_match_bg:237,current_bg:237,pointer:212,marker:120,prompt:212:bold,info:103,\
     header:103,border:60,separator:60,spinner:212";
pub const POINTER: &str = "▶";
pub const MARKER: &str = "✓";
pub const SEPARATOR: &str = "─";

pub fn prompt(label: &str) -> String {
    format!("{label} ❯ ")
}

/// The sticky header: scope as a pill, counts, then the key help (may be several lines).
pub fn header(scope: &str, counts: &str, keys: &str) -> String {
    format!(
        "\x1b[1;38;5;235;48;5;{PINK}m {scope} \x1b[0m {counts}\n\x1b[38;5;{MUTED}m{}\x1b[0m",
        // Color each line on its own: skim renders header lines separately.
        keys.replace('\n', &format!("\x1b[0m\n\x1b[38;5;{MUTED}m"))
    )
}

pub fn seg_style(seg: Seg) -> Style {
    match seg {
        Seg::Time => fg(110),
        // Size by magnitude, so the big transcripts stand out.
        Seg::Size(n) if n < MB => fg(108),
        Seg::Size(n) if n < 10 * MB => fg(179),
        Seg::Size(_) => fg(203),
        Seg::Id => fg(141),
        Seg::Project => fg(PINK),
        Seg::Favorite => fg(220),
        Seg::Note => fg(MUTED),
        Seg::Title => Style::default(),
        Seg::Mark => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        Seg::Leftover | Seg::Expiry => fg(214),
    }
}

/// Background session state: blocked ones need you, so they stand out.
pub fn job_state_style(state: State) -> Style {
    match state {
        State::Blocked => fg(214).add_modifier(Modifier::BOLD),
        State::Working => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        State::Done | State::Other => fg(MUTED),
    }
}

/// Background command: running under its session, or orphaned.
pub fn shell_style(orphan: bool) -> Style {
    if orphan {
        fg(214).add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    }
}

/// Secondary text in a row.
pub fn note_style() -> Style {
    fg(MUTED)
}

/// The SGR escape for the styles used here (foreground color and bold), for plain
/// stdout output.
pub fn sgr(style: Style) -> String {
    let mut codes = Vec::new();
    if style.add_modifier.contains(Modifier::BOLD) {
        codes.push("1".to_string());
    }
    match style.fg {
        Some(Color::Indexed(n)) => codes.push(format!("38;5;{n}")),
        Some(Color::Red) => codes.push("31".into()),
        Some(Color::Green) => codes.push("32".into()),
        Some(Color::Yellow) => codes.push("33".into()),
        Some(Color::Blue) => codes.push("34".into()),
        Some(Color::Magenta) => codes.push("35".into()),
        Some(Color::Cyan) => codes.push("36".into()),
        _ => {}
    }
    if codes.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", codes.join(";"))
    }
}

/// The speaker tag of a content-search row.
pub fn role_style(role: Role, color: bool) -> Style {
    match (role, color) {
        (_, false) => Style::default(),
        (Role::User, true) => fg(117).add_modifier(Modifier::BOLD),
        (Role::Assistant, true) => fg(222).add_modifier(Modifier::BOLD),
    }
}

/// Drawn before every session row (display only, not searched).
pub fn row_prefix() -> Span<'static> {
    Span::styled("│ ", fg(LINE))
}

/// `╭─ <project pill> N sessions`
pub fn group_line(label: &str, count: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled("╭─ ", fg(LINE)),
        Span::styled(
            format!(" {label} "),
            Style::default()
                .fg(Color::Indexed(231))
                .bg(Color::Indexed(61))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {count}"), fg(MUTED)),
    ])
}

/// ANSI SGR parameters for the preview pane.
pub struct PreviewColors {
    pub title: &'static str,
    pub label: &'static str,
    pub user: &'static str,
    pub assistant: &'static str,
}

pub const PREVIEW: PreviewColors = PreviewColors {
    title: "1;38;5;212",
    label: "38;5;103",
    user: "1;38;5;117",
    assistant: "1;38;5;222",
};
