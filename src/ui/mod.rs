//! Session UIs: plain list, fuzzy finder (skim) and numbered menu.
//! They share the [`Model`] and the delete confirmation flow.

pub mod fuzzy;
pub mod leftovers;
pub mod menu;
pub mod open;
pub mod report;
pub mod tasks;
pub mod theme;

use crate::claude::delete::{Leftover, delete_leftovers, delete_sessions, find_leftovers};
use crate::claude::running::running_session_ids;
use crate::claude::session::{self, Group, Scope, Session};
use crate::claude::{cleanup_period_days, home_dir};
use crate::favorites::{self, Favorites};
use crate::i18n::lang;
use crate::text::{human_size, pad_left, pad_right, short_time, truncate};
use anyhow::Result;
use leftovers::LeftoverItem;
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
    pub favorites: Favorites,
    /// Claude Code's `cleanupPeriodDays`.
    pub cleanup_days: u64,
    /// Data of sessions whose transcript is gone, in scope; see [`Model::load_leftovers`].
    pub leftovers: Vec<LeftoverItem>,
    /// Whether `reload` looks for leftovers again.
    with_leftovers: bool,
}

/// What a block of the list is headed by.
#[derive(Clone, Copy)]
pub enum Heading<'a> {
    /// Favorite sessions of every project shown, newest first, above everything else.
    Favorites,
    Project(&'a Group),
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
            cleanup_days: cleanup_period_days(&config),
            config,
            cwd,
            all,
            groups: Vec::new(),
            running: HashSet::new(),
            sort: Sort::Time,
            favorites: Favorites::load(&favorites::default_path()),
            leftovers: Vec::new(),
            with_leftovers: false,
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
        self.reload_favorites();
        if self.with_leftovers {
            self.leftovers = leftovers::load(self);
        }
        Ok(())
    }

    /// Finds the leftovers in scope, and again on every `reload`. Only the lists show
    /// them, so other commands (the session-start hook) do not pay for the search.
    pub fn load_leftovers(&mut self) {
        self.with_leftovers = true;
        self.leftovers = leftovers::load(self);
    }

    /// Bytes held by the leftovers in scope.
    pub fn leftover_bytes(&self) -> u64 {
        self.leftovers.iter().map(LeftoverItem::size).sum()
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

    /// Re-reads the favorites file (after Ctrl-O, or a change by another cck).
    pub fn reload_favorites(&mut self) {
        self.favorites = Favorites::load(self.favorites.path());
    }

    pub fn is_favorite(&self, s: &Session) -> bool {
        self.favorites.contains(&s.id)
    }

    /// The list by time: favorites first, then each project's other sessions.
    pub fn sections(&self) -> Vec<(Heading<'_>, Vec<(&Session, &Group)>)> {
        let mut favorites: Vec<(&Session, &Group)> = self
            .groups
            .iter()
            .flat_map(|g| g.sessions.iter().map(move |s| (s, g)))
            .filter(|(s, _)| self.is_favorite(s))
            .collect();
        favorites.sort_by_key(|(s, _)| std::cmp::Reverse(s.modified));
        let mut out = Vec::new();
        if !favorites.is_empty() {
            out.push((Heading::Favorites, favorites));
        }
        for g in &self.groups {
            let rest: Vec<(&Session, &Group)> = g
                .sessions
                .iter()
                .filter(|s| !self.is_favorite(s))
                .map(|s| (s, g))
                .collect();
            if !rest.is_empty() {
                out.push((Heading::Project(g), rest));
            }
        }
        out
    }

    /// Every session with its group, in the current sort order. By size it is one flat
    /// list (favorites get no special place: this view is for finding what is big).
    pub fn ordered(&self) -> Vec<(&Session, &Group)> {
        match self.sort {
            Sort::Time => self.sections().into_iter().flat_map(|(_, v)| v).collect(),
            Sort::Size => {
                let mut all: Vec<(&Session, &Group)> = self
                    .groups
                    .iter()
                    .flat_map(|g| g.sessions.iter().map(move |s| (s, g)))
                    .collect();
                // Stable: equal sizes keep their recency order.
                all.sort_by_key(|(s, _)| std::cmp::Reverse(s.total_size()));
                all
            }
        }
    }

    /// Whole days until Claude Code's cleanup may delete `s`, counted from its last
    /// change. Zero or less: it may go at the next cleanup.
    pub fn days_left(&self, s: &Session) -> i64 {
        let idle = std::time::SystemTime::now()
            .duration_since(s.modified)
            .map_or(0, |d| d.as_secs() / 86_400);
        self.cleanup_days as i64 - idle as i64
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

    /// Counts, disk usage and order, for the finder header; then the leftovers, which
    /// only the list by size shows.
    pub fn counts_label(&self) -> String {
        let l = lang();
        let mut label = format!(
            "{} · {} · {}",
            l.list_counts(self.total(), self.groups.len(), self.all),
            l.usage(&human_size(self.total_bytes())),
            l.sort_label(self.sort)
        );
        let n = self.leftovers.len();
        if n > 0 {
            label += " · ";
            label += &match self.sort {
                Sort::Time => l.leftovers_hint(n),
                Sort::Size => l.leftovers_listed(n, &human_size(self.leftover_bytes())),
            };
        }
        label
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
    for (heading, sessions) in model.sections() {
        let favorites = matches!(heading, Heading::Favorites);
        if model.all {
            let label = match heading {
                Heading::Favorites => l.favorites_group().to_string(),
                Heading::Project(g) => project_label(g),
            };
            println!("  {}", l.group_header(&label, sessions.len()));
        }
        for (s, g) in sessions {
            let mut line = session_columns(model, s, 60, color);
            // Favorites of several projects share a block: name each one's project.
            if favorites && model.all {
                line += &format!("  · {}", project_label(g));
            }
            println!("  {line}");
        }
    }
    leftovers::print_section(model);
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

/// `MM-DD HH:MM   SIZE  ID8  [★ ]title  ● running`. With `color`, the marks are colored.
pub fn session_columns(model: &Model, s: &Session, title_width: usize, color: bool) -> String {
    let mark = match (model.is_running(s), color) {
        (false, _) => String::new(),
        (true, false) => format!("  {}", running_mark()),
        (true, true) => format!("  {RUNNING_ANSI}{}{RESET_ANSI}", running_mark()),
    };
    let star = match (model.is_favorite(s), color) {
        (false, _) => "",
        (true, false) => "★ ",
        (true, true) => "\x1b[38;5;220m★\x1b[0m ",
    };
    format!(
        "{}  {}  {}  {star}{}{mark}",
        short_time(s.modified),
        pad_left(&human_size(s.total_size()), 6),
        &s.id[..8],
        truncate(display_title(s), title_width)
    )
}

/// Loads the favorites file afresh, applies `f`, saves if `f` says something changed.
/// Starting from the file (not the copy in the model) keeps changes another cck made
/// meanwhile.
pub fn update_favorites(model: &Model, f: impl FnOnce(&mut Favorites) -> bool) -> Result<()> {
    let mut fav = Favorites::load(model.favorites.path());
    if f(&mut fav) {
        fav.save()?;
    }
    Ok(())
}

/// What happened after the user picked sessions to delete.
pub enum Outcome {
    /// Nothing was deleted (only running sessions picked, or the user said no).
    Unchanged,
    Deleted,
    /// stdin closed: stop the UI.
    Quit,
}

/// Lists what was picked, asks for confirmation, deletes, prints a report.
/// Running sessions are dropped up front; `delete_sessions` checks again right
/// before deleting each one in case it was resumed meanwhile. Picked leftovers are
/// listed too, and deleting sessions also cleans every other leftover, as it always
/// has; each leftover is looked up again right before it goes.
pub fn confirm_and_delete(
    model: &Model,
    picked: &[&Session],
    picked_leftovers: &[&LeftoverItem],
) -> Result<Outcome> {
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
    if targets.is_empty() && picked_leftovers.is_empty() {
        return Ok(Outcome::Unchanged);
    }

    println!();
    if !targets.is_empty() {
        println!("{}", l.will_delete(targets.len()));
    }
    for s in &targets {
        println!(
            "  {}  {}  {}{}",
            &s.id[..8],
            short_time(s.modified),
            if model.is_favorite(s) { "★ " } else { "" },
            truncate(display_title(s), 56)
        );
    }
    let favorite_count = targets.iter().filter(|s| model.is_favorite(s)).count();
    if favorite_count > 0 {
        println!("{}", l.deleting_favorites(favorite_count));
    }
    if !picked_leftovers.is_empty() {
        println!("{}", l.will_delete_leftovers(picked_leftovers.len()));
    }
    for item in picked_leftovers {
        println!(
            "  {}  {}  {}  {}{}",
            &item.id()[..8],
            short_time(item.modified()),
            pad_left(&human_size(item.size()), 6),
            truncate(item.title(), 48),
            if item.first_prompt.is_some() {
                l.recalled_mark()
            } else {
                ""
            }
        );
    }
    let others: Vec<Leftover> = if targets.is_empty() {
        Vec::new()
    } else {
        let picked_ids: HashSet<&str> = picked_leftovers.iter().map(|i| i.id()).collect();
        find_leftovers(&model.config)
            .into_iter()
            .filter(|o| !picked_ids.contains(o.id.as_str()))
            .collect()
    };
    if !others.is_empty() {
        let size: u64 = others.iter().map(Leftover::size).sum();
        println!("{}", l.will_clean_orphans(others.len(), &human_size(size)));
    }
    let Some(answer) = prompt(l.confirm_prompt())? else {
        return Ok(Outcome::Quit);
    };
    if !answer.trim().to_lowercase().starts_with('y') {
        println!("{}", l.cancelled());
        return Ok(Outcome::Unchanged);
    }

    let mut changed = false;
    if !targets.is_empty() {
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
        if favorite_count > 0
            && let Err(e) = update_favorites(model, |fav| fav.remove(&report.deleted))
        {
            eprintln!("{}", l.favorites_save_failed(&format!("{e:#}")));
        }
        changed |= !report.deleted.is_empty();
    }
    let mut leftovers: Vec<&Leftover> = picked_leftovers.iter().map(|i| &i.leftover).collect();
    leftovers.extend(&others);
    if !leftovers.is_empty() {
        let cleaned = delete_leftovers(&model.config, &leftovers);
        for id in &cleaned.skipped {
            println!("{}", l.leftover_skipped(id));
        }
        for (path, err) in &cleaned.failed {
            eprintln!("{}", l.delete_failed(&path.display().to_string(), err));
        }
        if cleaned.removed > 0 {
            println!(
                "{}",
                l.orphans_report(cleaned.removed, &human_size(cleaned.freed_bytes))
            );
        }
        changed |= cleaned.removed > 0;
    }
    Ok(if changed {
        Outcome::Deleted
    } else {
        Outcome::Unchanged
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
            favorites: Favorites::load(Path::new("/nonexistent/cck/favorites.json")),
            cleanup_days: 30,
            leftovers: Vec::new(),
            with_leftovers: false,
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

    #[test]
    fn favorites_come_first_by_time_but_not_by_size() {
        let id = |n: u32| format!("0123abcd-0000-4000-8000-{n:012}");
        let mut m = model(vec![
            s(&id(1), "a", 1, 10, 0),
            s(&id(2), "b", 2, 5, 0),
            s(&id(3), "a", 3, 50, 0),
            s(&id(4), "b", 4, 1, 0),
        ]);
        m.favorites.toggle(&[id(4), id(3)]);
        let heads: Vec<String> = m
            .sections()
            .iter()
            .map(|(h, v)| {
                let name = match h {
                    Heading::Favorites => "fav".to_string(),
                    Heading::Project(g) => g.project_dir.clone(),
                };
                format!("{name}:{}", v.len())
            })
            .collect();
        assert_eq!(heads, ["fav:2", "a:1", "b:1"]);
        let short = |m: &Model| -> Vec<String> {
            m.ordered()
                .iter()
                .map(|(s, _)| s.id[24..].to_string())
                .collect()
        };
        assert_eq!(
            short(&m),
            [
                "000000000003",
                "000000000004",
                "000000000001",
                "000000000002"
            ]
        );
        m.sort = Sort::Size;
        assert_eq!(
            short(&m),
            [
                "000000000003",
                "000000000001",
                "000000000002",
                "000000000004"
            ]
        );
    }
}
