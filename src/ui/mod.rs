//! Session UIs: plain list, fuzzy finder (skim) and numbered menu.
//! They share the [`Model`] and the delete confirmation flow.

pub mod fuzzy;
pub mod menu;
pub mod tasks;
pub mod theme;

use crate::claude::delete::{delete_orphans, delete_sessions, find_orphans};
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
    pub sort: Sort,
}

/// Order of the session list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// Grouped by project, most recently modified first.
    Time,
    /// One flat list, largest first (by what deleting would free).
    Size,
}

impl Model {
    pub fn load(config: PathBuf, cwd: PathBuf, all: bool) -> Result<Self> {
        let mut model = Model {
            config,
            cwd,
            all,
            groups: Vec::new(),
            running: HashSet::new(),
            sort: Sort::Time,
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

    /// Bytes held by every session on screen.
    pub fn total_bytes(&self) -> u64 {
        self.groups
            .iter()
            .flat_map(|g| &g.sessions)
            .map(Session::total_size)
            .sum()
    }

    /// Every session with its group, in the current sort order.
    pub fn ordered(&self) -> Vec<(&Session, &Group)> {
        let mut all: Vec<(&Session, &Group)> = self
            .groups
            .iter()
            .flat_map(|g| g.sessions.iter().map(move |s| (s, g)))
            .collect();
        if self.sort == Sort::Size {
            // Stable: equal sizes keep their recency order.
            all.sort_by_key(|(s, _)| std::cmp::Reverse(s.total_size()));
        }
        all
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
        let l = lang();
        let summary = l.list_summary(self.total(), self.groups.len(), self.all);
        let usage = l.usage(&human_size(self.total_bytes()));
        format!("{}   {summary} · {usage}", self.scope_label())
    }

    /// The project shown, or "all projects".
    pub fn scope_label(&self) -> String {
        match self.groups.first() {
            Some(g) if !self.all => project_label(g),
            _ => lang().all_projects().to_string(),
        }
    }

    /// Counts, disk usage and order, for the finder header.
    pub fn counts_label(&self) -> String {
        let l = lang();
        format!(
            "{} · {} · {}",
            l.list_counts(self.total(), self.groups.len(), self.all),
            l.usage(&human_size(self.total_bytes())),
            l.sort_label(self.sort)
        )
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
        pad_left(&human_size(s.total_size()), 6),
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
/// before deleting in case one was resumed meanwhile. Leftovers of sessions whose
/// transcript is already gone are listed too and removed with the same answer.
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
    let orphans = find_orphans(&model.config);
    if !orphans.is_empty() {
        let size: u64 = orphans.iter().map(|o| o.size).sum();
        println!("{}", l.will_clean_orphans(orphans.len(), &human_size(size)));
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
    if !orphans.is_empty() {
        let cleaned = delete_orphans(&model.config, &orphans);
        for (path, err) in &cleaned.failed {
            eprintln!("{}", l.delete_failed(&path.display().to_string(), err));
        }
        if cleaned.removed > 0 {
            println!(
                "{}",
                l.orphans_report(cleaned.removed, &human_size(cleaned.freed_bytes))
            );
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn s(id: &str, project: &str, age: u64, size: u64, extra: u64) -> Session {
        Session {
            id: id.into(),
            path: PathBuf::new(),
            project_dir: project.into(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age),
            size,
            extra,
            title: String::new(),
            cwd: None,
        }
    }

    fn model(sessions: Vec<Session>) -> Model {
        Model {
            config: PathBuf::new(),
            cwd: PathBuf::new(),
            all: true,
            groups: session::group_by_project(sessions),
            running: HashSet::new(),
            sort: Sort::Time,
        }
    }

    fn ids(m: &Model) -> Vec<&str> {
        m.ordered().iter().map(|(s, _)| s.id.as_str()).collect()
    }

    #[test]
    fn sorts_by_time_or_by_what_deleting_frees() {
        let mut m = model(vec![
            s("new", "a", 1, 10, 0),
            s("mid", "b", 2, 5, 100), // small transcript, big data
            s("old", "a", 3, 50, 0),
            s("tie", "c", 4, 50, 0),
        ]);
        // By time: grouped by project.
        assert_eq!(ids(&m), ["new", "old", "mid", "tie"]);
        m.sort = Sort::Size;
        assert_eq!(ids(&m), ["mid", "old", "tie", "new"]);
        assert_eq!(m.total_bytes(), 215);
    }
}
