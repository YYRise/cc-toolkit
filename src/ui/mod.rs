//! Session UIs: plain list, fuzzy finder (skim) and numbered menu.
//! They share the [`Model`] and the delete confirmation flow.

pub mod fuzzy;
pub mod menu;
pub mod tasks;
pub mod theme;

use crate::claude::delete::delete_sessions;
use crate::claude::home_dir;
use crate::claude::running::running_session_ids;
use crate::claude::session::{self, Group, Scope, Session};
use crate::i18n::lang;
use crate::text::{human_size, pad_left, pad_right, short_time, truncate};
use anyhow::Result;
use std::collections::HashSet;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Sessions on screen plus what is needed to reload them after a delete.
pub struct Model {
    pub config: PathBuf,
    pub cwd: PathBuf,
    pub all: bool,
    pub groups: Vec<Group>,
    pub running: HashSet<String>,
}

impl Model {
    pub fn load(config: PathBuf, cwd: PathBuf, all: bool) -> Result<Self> {
        let mut model = Model {
            config,
            cwd,
            all,
            groups: Vec::new(),
            running: HashSet::new(),
        };
        model.reload()?;
        Ok(model)
    }

    pub fn reload(&mut self) -> Result<()> {
        let scope = if self.all {
            Scope::All
        } else {
            Scope::Project(self.cwd.clone())
        };
        self.groups = session::group_by_project(session::load(&self.config, &scope)?);
        self.running = running_session_ids(&self.config);
        Ok(())
    }

    pub fn total(&self) -> usize {
        self.groups.iter().map(|g| g.sessions.len()).sum()
    }

    /// A session on screen and its group.
    pub fn find(&self, id: &str) -> Option<(&Session, &Group)> {
        self.groups
            .iter()
            .find_map(|g| g.sessions.iter().find(|s| s.id == id).map(|s| (s, g)))
    }

    pub fn is_running(&self, s: &Session) -> bool {
        self.running.contains(&s.id)
    }

    /// First line of every view: scope and counts.
    pub fn summary_line(&self) -> String {
        let summary = lang().list_summary(self.total(), self.groups.len(), self.all);
        format!("{}   {summary}", self.scope_label())
    }

    /// The project shown, or "all projects".
    pub fn scope_label(&self) -> String {
        match self.groups.first() {
            Some(g) if !self.all => project_label(g),
            _ => lang().all_projects().to_string(),
        }
    }

    /// Counts only, for the finder header (the layout already shows the order).
    pub fn counts_label(&self) -> String {
        lang().list_counts(self.total(), self.groups.len(), self.all)
    }
}

/// Title for display, with a placeholder when the transcript had none.
pub fn display_title(s: &Session) -> &str {
    if s.title.is_empty() {
        lang().no_content()
    } else {
        &s.title
    }
}

/// Human label for a project: its real cwd with `~` for home; desktop-app scratch
/// workspaces shortened; falls back to the encoded directory name.
pub fn project_label(g: &Group) -> String {
    let Some(cwd) = &g.cwd else {
        return g.project_dir.clone();
    };
    let path = Path::new(cwd);
    if cwd.contains("/Library/Application Support/Claude/scratch-workspaces/") {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return format!("{} {name}", lang().desktop_scratch());
    }
    project_label_of(cwd)
}

/// `path` with `~` for the home directory.
pub fn project_label_of(path: &str) -> String {
    match Path::new(path).strip_prefix(home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.to_string(),
    }
}

/// `cck sessions --list`: print and exit.
pub fn print_list(model: &Model) {
    let l = lang();
    let color = use_color();
    println!("{}", model.summary_line());
    println!();
    println!("  {}", column_header());
    for g in &model.groups {
        if model.all {
            println!("  {}", l.group_header(&project_label(g), g.sessions.len()));
        }
        for s in &g.sessions {
            println!("  {}", session_columns(model, s, 60, color));
        }
    }
}

pub fn column_header() -> String {
    let l = lang();
    format!(
        "{}  {}  {}  {}",
        pad_right(l.col_modified(), 11),
        pad_left(l.col_size(), 6),
        pad_right("ID", 8),
        l.col_title()
    )
}

/// The mark after a running session's title: `● running`.
pub fn running_mark() -> String {
    format!("● {}", lang().running())
}

/// Bold green, for the running mark (a live session you can resume).
const RUNNING_ANSI: &str = "\x1b[1;32m";
const RESET_ANSI: &str = "\x1b[0m";

/// Whether to color plain stdout output: only on a terminal, and not when `NO_COLOR`
/// is set (<https://no-color.org>). Piped output stays plain text for grep and scripts.
pub fn use_color() -> bool {
    std::io::stdout().is_terminal() && no_color_unset()
}

/// `NO_COLOR` set to a non-empty value disables color.
pub fn no_color_unset() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// `MM-DD HH:MM   SIZE  ID8  title  ● running`. With `color`, the mark is bold green.
pub fn session_columns(model: &Model, s: &Session, title_width: usize, color: bool) -> String {
    let mark = match (model.is_running(s), color) {
        (false, _) => String::new(),
        (true, false) => format!("  {}", running_mark()),
        (true, true) => format!("  {RUNNING_ANSI}{}{RESET_ANSI}", running_mark()),
    };
    format!(
        "{}  {}  {}  {}{mark}",
        short_time(s.modified),
        pad_left(&human_size(s.size), 6),
        &s.id[..8],
        truncate(display_title(s), title_width)
    )
}

/// What happened after the user picked sessions to delete.
pub enum Outcome {
    /// Nothing was deleted (only running sessions picked, or the user said no).
    Unchanged,
    Deleted,
    /// stdin closed: stop the UI.
    Quit,
}

/// Lists the picked sessions, asks for confirmation, deletes, prints a report.
/// Running sessions are dropped up front; `delete_sessions` checks again right
/// before deleting in case one was resumed meanwhile.
pub fn confirm_and_delete(model: &Model, picked: &[&Session]) -> Result<Outcome> {
    let l = lang();
    let mut targets = Vec::new();
    for s in picked {
        if model.is_running(s) {
            println!(
                "{}",
                l.skipped_running(&s.id[..8], &truncate(display_title(s), 50))
            );
        } else {
            targets.push(*s);
        }
    }
    if targets.is_empty() {
        return Ok(Outcome::Unchanged);
    }

    println!();
    println!("{}", l.will_delete(targets.len()));
    for s in &targets {
        println!(
            "  {}  {}  {}",
            &s.id[..8],
            short_time(s.modified),
            truncate(display_title(s), 56)
        );
    }
    let Some(answer) = prompt(l.confirm_prompt())? else {
        return Ok(Outcome::Quit);
    };
    if !answer.trim().to_lowercase().starts_with('y') {
        println!("{}", l.cancelled());
        return Ok(Outcome::Unchanged);
    }

    let report = delete_sessions(&model.config, &targets);
    for id in &report.skipped_running {
        println!("{}", l.became_running(&id[..8]));
    }
    for (id, err) in &report.failed {
        eprintln!("{}", l.delete_failed(id, err));
    }
    println!(
        "{}",
        l.deleted_report(report.deleted.len(), &human_size(report.freed_bytes))
    );
    Ok(if report.deleted.is_empty() {
        Outcome::Unchanged
    } else {
        Outcome::Deleted
    })
}

/// Prints `msg` and reads one line. `None` when stdin is closed (Ctrl+D).
pub fn prompt(msg: &str) -> Result<Option<String>> {
    print!("{msg}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        println!();
        return Ok(None);
    }
    Ok(Some(line.trim_end_matches(['\r', '\n']).to_string()))
}
