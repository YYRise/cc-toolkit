//! Session UIs: plain list, fuzzy finder (skim) and numbered menu.
//! They share the [`Model`] and the delete confirmation flow.

pub mod export;
pub mod filter;
pub mod fuzzy;
pub mod helppage;
pub mod hints;
pub mod leftovers;
pub mod menu;
pub mod open;
pub mod picked;
pub mod range;
pub mod renaming;
pub mod report;
pub mod tasks;
pub mod theme;

use crate::claude::delete::{
    Leftover, Unreadable, delete_leftovers, delete_sessions, is_session_id,
};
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
    /// What could not be read when looking for leftovers: then none are listed.
    pub leftovers_unreadable: Option<PathBuf>,
    /// Whether `reload` looks for leftovers again.
    with_leftovers: bool,
    /// Sessions these reject are dropped on every load.
    pub filters: filter::Filters,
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
        Self::load_filtered(config, cwd, all, filter::Filters::default())
    }

    /// As [`Model::load`], keeping only the sessions `filters` accept.
    pub fn load_filtered(
        config: PathBuf,
        cwd: PathBuf,
        all: bool,
        filters: filter::Filters,
    ) -> Result<Self> {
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
            leftovers_unreadable: None,
            with_leftovers: false,
            filters,
        };
        model.reload()?;
        Ok(model)
    }

    /// As [`Model::load`], with the favorites file at `favorites`: tests never read or
    /// write the real one.
    #[cfg(test)]
    pub fn load_test(config: PathBuf, cwd: PathBuf, all: bool, favorites: &Path) -> Result<Self> {
        let mut model = Model {
            cleanup_days: 30,
            config,
            cwd,
            all,
            groups: Vec::new(),
            running: HashSet::new(),
            sort: Sort::Time,
            favorites: Favorites::load(favorites),
            leftovers: Vec::new(),
            leftovers_unreadable: None,
            with_leftovers: false,
            filters: filter::Filters::default(),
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
        self.apply_filters();
        if self.with_leftovers {
            self.find_leftovers();
        }
        Ok(())
    }

    /// Finds the leftovers in scope, and again on every `reload`. Only the lists show
    /// them, so other commands (the session-start hook) do not pay for the search.
    pub fn load_leftovers(&mut self) {
        self.with_leftovers = true;
        self.find_leftovers();
    }

    fn find_leftovers(&mut self) {
        (self.leftovers, self.leftovers_unreadable) = match leftovers::load(self) {
            Ok(items) => (items, None),
            Err(Unreadable(path)) => (Vec::new(), Some(path)),
        };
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

    /// `⌛3d` for a session Claude Code's cleanup may delete within [`SOON_DAYS`].
    pub fn expiry_mark(&self, s: &Session) -> Option<String> {
        let days = self.days_left(s);
        (days <= SOON_DAYS).then(|| lang().expiry_mark(days))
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
        let mut line = format!("{}   {summary} · {usage}", self.scope_label());
        if self.filters.any() {
            line += " · ";
            line += &self.filters.describe();
        }
        line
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
        if self.filters.any() {
            label += " · ";
            label += &self.filters.describe();
        }
        let n = self.leftovers.len();
        if self.leftovers_unreadable.is_some() {
            label += " · ";
            label += l.leftovers_not_listed();
        } else if n > 0 {
            label += " · ";
            label += &match self.sort {
                Sort::Time => l.leftovers_hint(n),
                Sort::Size => l.leftovers_listed(n, &human_size(self.leftover_bytes())),
            };
        }
        label
    }
}

/// Sessions Claude Code's cleanup may delete within this many days are marked in the
/// lists, and favorites among them are mentioned when a Claude Code session starts.
pub const SOON_DAYS: i64 = 7;

/// Orange, for the mark of a session the cleanup may delete soon.
pub const EXPIRY_ANSI: &str = "\x1b[38;5;214m";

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

/// `MM-DD HH:MM   SIZE  ID8  [★ ]title  [⌛3d]  [● running]`. With `color`, the marks
/// are colored.
pub fn session_columns(model: &Model, s: &Session, title_width: usize, color: bool) -> String {
    let expiry = match (model.expiry_mark(s), color) {
        (None, _) => String::new(),
        (Some(m), false) => format!("  {m}"),
        (Some(m), true) => format!("  {EXPIRY_ANSI}{m}{RESET_ANSI}"),
    };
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
        "{}  {}  {}  {star}{}{expiry}{mark}",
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
    /// Nothing was deleted: the user said no, or all that was picked was kept (it runs,
    /// changed since it was listed, or is no longer a leftover).
    Unchanged,
    Deleted,
    /// stdin closed: stop the UI.
    Quit,
}

/// Lists what was picked, asks for confirmation, deletes, prints a report.
/// Running sessions are dropped up front; `delete_sessions` checks again right
/// before deleting each one in case it was resumed meanwhile, and keeps any whose
/// transcript changed since it was listed. Picked leftovers are listed in a section
/// of their own, and only they go: each is looked up again right before it goes.
pub fn confirm_and_delete(
    model: &Model,
    picked: &[&Session],
    picked_leftovers: &[&LeftoverItem],
) -> Result<Outcome> {
    confirm_and_delete_with(model, picked, picked_leftovers, prompt)
}

/// From this many at once (sessions and leftovers), deleting asks for the count
/// instead of `y`.
const TYPE_COUNT_FROM: usize = 10;

/// What a delete is about, worked out from the model before asking: nothing here
/// reads the disk.
#[derive(Debug)]
struct DeletePlan<'a> {
    /// Picked sessions that are not running.
    sessions: Vec<&'a Session>,
    /// Picked sessions that are running: never deleted.
    running: Vec<&'a Session>,
    leftovers: Vec<&'a LeftoverItem>,
    /// How many of `sessions` are favorites.
    favorites: usize,
    /// The favorites file cannot be read: any session may be a favorite, so any
    /// delete asks for the count.
    favorites_unknown: bool,
    /// Bytes deleting all of it frees.
    size: u64,
    /// The number to type to confirm; `None` when `y` will do.
    typed: Option<usize>,
}

impl DeletePlan<'_> {
    fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.leftovers.is_empty()
    }
}

/// Plans deleting `picked` and `leftovers`. Only these go: deleting a session takes its
/// own data, never another session's leftovers.
fn plan_delete<'a>(
    model: &Model,
    picked: &[&'a Session],
    leftovers: &[&'a LeftoverItem],
) -> DeletePlan<'a> {
    let (running, sessions): (Vec<&Session>, Vec<&Session>) =
        picked.iter().partition(|s| model.is_running(s));
    let favorites = sessions.iter().filter(|s| model.is_favorite(s)).count();
    let size = sessions.iter().map(|s| s.total_size()).sum::<u64>()
        + leftovers.iter().map(|i| i.size()).sum::<u64>();
    let count = sessions.len() + leftovers.len();
    let favorites_unknown = model.favorites.problem().is_some();
    let typed = (count >= TYPE_COUNT_FROM || favorites > 0 || favorites_unknown).then_some(count);
    DeletePlan {
        sessions,
        running,
        leftovers: leftovers.to_vec(),
        favorites,
        favorites_unknown,
        size,
        typed,
    }
}

/// Whether `answer` says yes. Without `typed`, `y` (or `yes`) does; with it, only that
/// number does, in ASCII or full-width digits (as Chinese input methods type them).
/// Anything else, an empty line included, is a no.
fn confirms(answer: &str, typed: Option<usize>) -> bool {
    let answer = answer.trim();
    match typed {
        None => answer.to_lowercase().starts_with('y'),
        Some(n) => {
            let ascii: String = answer
                .chars()
                .map(|c| match c {
                    '\u{ff10}'..='\u{ff19}' => char::from_digit(c as u32 - 0xff10, 10).unwrap_or(c),
                    c => c,
                })
                .collect();
            ascii == n.to_string()
        }
    }
}

/// The list shown before asking: what goes, and notes on favorites. With
/// `--all-projects` each line ends with its project, since sessions of different
/// projects may share a title.
fn plan_lines(model: &Model, plan: &DeletePlan) -> Vec<String> {
    let l = lang();
    let project = |label: &str| {
        if model.all {
            format!("  · {label}")
        } else {
            String::new()
        }
    };
    let mut lines = Vec::new();
    if !plan.sessions.is_empty() {
        lines.push(l.will_delete(plan.sessions.len()));
    }
    for s in &plan.sessions {
        let label = model
            .find(&s.id)
            .map_or_else(|| s.project_dir.clone(), |(_, g)| project_label(g));
        lines.push(format!(
            "  {}  {}  {}{}{}",
            &s.id[..8],
            short_time(s.modified),
            if model.is_favorite(s) { "★ " } else { "" },
            truncate(display_title(s), 56),
            project(&label)
        ));
    }
    if plan.favorites > 0 {
        lines.push(l.deleting_favorites(plan.favorites));
    }
    if plan.favorites_unknown {
        let path = project_label_of(&model.favorites.path().to_string_lossy());
        lines.push(l.favorites_unknown(&path));
    }
    if !plan.leftovers.is_empty() {
        lines.push(l.will_delete_leftovers(plan.leftovers.len()));
    }
    for item in &plan.leftovers {
        lines.push(format!(
            "  {}  {}  {}  {}{}{}",
            &item.id()[..8],
            short_time(item.modified()),
            pad_left(&human_size(item.size()), 6),
            truncate(item.title(), 48),
            if item.first_prompt.is_some() {
                l.recalled_mark()
            } else {
                ""
            },
            project(item.project_label())
        ));
    }
    lines
}

/// [`confirm_and_delete`], asking with `ask`.
fn confirm_and_delete_with(
    model: &Model,
    picked: &[&Session],
    picked_leftovers: &[&LeftoverItem],
    mut ask: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<Outcome> {
    let l = lang();
    let plan = plan_delete(model, picked, picked_leftovers);
    for s in &plan.running {
        println!(
            "{}",
            l.skipped_running(&s.id[..8], &truncate(display_title(s), 50))
        );
    }
    if plan.is_empty() {
        return Ok(Outcome::Unchanged);
    }

    println!();
    for line in plan_lines(model, &plan) {
        println!("{line}");
    }
    let history = project_label_of(&model.config.join("history.jsonl").to_string_lossy());
    println!("{}", l.history_kept(&history));
    let what = l.delete_what(plan.sessions.len(), plan.leftovers.len());
    let size = human_size(plan.size);
    let question = match plan.typed {
        Some(n) => l.confirm_delete_typed(&what, &size, n),
        None => l.confirm_delete(&what, &size),
    };
    let Some(answer) = ask(&question)? else {
        return Ok(Outcome::Quit);
    };
    if !confirms(&answer, plan.typed) {
        println!("{}", l.cancelled());
        return Ok(Outcome::Unchanged);
    }

    let mut changed = false;
    if !plan.sessions.is_empty() {
        let report = delete_sessions(&model.config, &plan.sessions);
        for id in &report.skipped_running {
            println!("{}", l.became_running(&id[..8]));
        }
        for id in &report.skipped_changed {
            println!("{}", l.changed_since_listed(&id[..8]));
        }
        for (id, err) in &report.failed {
            eprintln!("{}", l.delete_failed(id, err));
        }
        println!(
            "{}",
            l.deleted_report(report.deleted.len(), &human_size(report.freed_bytes))
        );
        if plan.favorites > 0
            && let Err(e) = update_favorites(model, |fav| fav.remove(&report.deleted))
        {
            eprintln!("{}", l.favorites_save_failed(&format!("{e:#}")));
        }
        changed |= !report.deleted.is_empty();
    }
    if !plan.leftovers.is_empty() {
        let leftovers: Vec<&Leftover> = plan.leftovers.iter().map(|i| &i.leftover).collect();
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

/// From this many at once, unmarking favorites asks first.
const UNMARK_ASK_FROM: usize = 2;

/// What Ctrl-O did.
#[derive(Debug, PartialEq, Eq)]
pub enum Marked {
    /// Saved, or nothing to change.
    Done,
    /// The user said no.
    Cancelled,
    /// Saving failed; the error is printed.
    Failed,
    /// stdin closed: stop the UI.
    Quit,
}

/// The favorites Ctrl-O on `ids` unmarks, each once: all of them when every one is a
/// favorite (as [`Favorites::toggle`] decides), else none.
fn unmarked_by_toggle(fav: &Favorites, ids: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().filter(|id| is_session_id(id)).cloned().collect();
    ids.sort();
    ids.dedup();
    if ids.iter().all(|id| fav.contains(id)) {
        ids
    } else {
        Vec::new()
    }
}

/// Ctrl-O: marks `ids` as favorites, or unmarks them when all already are. Unmarking
/// two or more lists them and asks first, default no.
pub fn toggle_favorites(model: &Model, ids: &[String]) -> Result<Marked> {
    toggle_favorites_with(model, ids, prompt)
}

/// [`toggle_favorites`], asking with `ask`.
fn toggle_favorites_with(
    model: &Model,
    ids: &[String],
    mut ask: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<Marked> {
    let l = lang();
    // Decided on the list as shown.
    let unmark = unmarked_by_toggle(&model.favorites, ids);
    if unmark.len() >= UNMARK_ASK_FROM {
        println!();
        println!("{}", l.will_unfavorite(unmark.len()));
        for s in model.groups.iter().flat_map(|g| &g.sessions) {
            if unmark.contains(&s.id) {
                println!(
                    "  {}  {}  ★ {}",
                    &s.id[..8],
                    short_time(s.modified),
                    truncate(display_title(s), 56)
                );
            }
        }
        let Some(answer) = ask(l.confirm_unfavorite())? else {
            return Ok(Marked::Quit);
        };
        if !confirms(&answer, None) {
            println!("{}", l.cancelled());
            return Ok(Marked::Cancelled);
        }
    }
    let saved = update_favorites(model, |fav| {
        if unmark.is_empty() {
            // Marking: if another cck marked them all meanwhile, toggling now would
            // unmark them without asking. Leave them.
            if !unmarked_by_toggle(fav, ids).is_empty() {
                return false;
            }
            fav.toggle(ids);
            true
        } else {
            fav.remove(&unmark)
        }
    });
    if let Err(e) = saved {
        eprintln!("{}", l.favorites_save_failed(&format!("{e:#}")));
        return Ok(Marked::Failed);
    }
    Ok(Marked::Done)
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
            branch: None,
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
            leftovers_unreadable: None,
            with_leftovers: false,
            filters: Default::default(),
        }
    }

    fn ids(m: &Model) -> Vec<&str> {
        m.ordered().iter().map(|(s, _)| s.id.as_str()).collect()
    }

    #[test]
    fn lists_mark_sessions_near_cleanup() {
        let day = 86_400;
        let aged = |id: &str, secs: u64| Session {
            modified: SystemTime::now() - Duration::from_secs(secs),
            title: "t".into(),
            ..s(id, "a", 0, 1, 0)
        };
        let m = model(vec![
            aged("fresh000", day),
            aged("soon0000", 25 * day + 60),
            aged("gone0000", 31 * day),
        ]);
        let line = |id: &str| session_columns(&m, m.find(id).unwrap().0, 60, false);
        assert!(!line("fresh000").contains('⌛'));
        assert!(line("soon0000").ends_with(&format!("t  {}", lang().expiry_mark(5))));
        assert!(line("gone0000").ends_with(&lang().expiry_mark(-1)));
        assert_eq!(
            m.expiry_mark(m.find("soon0000").unwrap().0),
            Some(lang().expiry_mark(5))
        );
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

/// The delete and unmark confirmations, with answers given in place of stdin.
#[cfg(test)]
mod confirm_tests {
    use super::leftovers::tests as fixture;
    use super::*;
    use std::fs;

    /// `n` sessions of project `/w/app`, and a prompt history naming them.
    fn config(n: usize) -> (tempfile::TempDir, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("projects/-w-app");
        fs::create_dir_all(&p).unwrap();
        let ids: Vec<String> = (1..=n)
            .map(|i| format!("0123abcd-0000-4000-8000-{i:012x}"))
            .collect();
        let line = r#"{"type":"user","cwd":"/w/app","message":{"content":"hi"}}"#;
        for id in &ids {
            fs::write(p.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
        }
        let history: String = ids
            .iter()
            .map(|id| {
                let v = serde_json::json!({"display": "hi", "project": "/w/app", "sessionId": id});
                format!("{v}\n")
            })
            .collect();
        fs::write(dir.path().join("history.jsonl"), history).unwrap();
        (dir, ids)
    }

    fn load(dir: &Path) -> Model {
        let fav = dir.join("favorites.json");
        Model::load_test(dir.to_path_buf(), "/w/app".into(), true, &fav).unwrap()
    }

    fn sessions(m: &Model) -> Vec<&Session> {
        m.groups.iter().flat_map(|g| &g.sessions).collect()
    }

    fn transcript(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("projects/-w-app/{id}.jsonl"))
    }

    fn mark(path: &Path, ids: &[String]) {
        let mut fav = Favorites::load(path);
        for id in ids {
            if !fav.contains(id) {
                fav.toggle(std::slice::from_ref(id));
            }
        }
        fav.save().unwrap();
    }

    fn never(_: &str) -> Result<Option<String>> {
        panic!("asked")
    }

    #[test]
    fn y_or_the_count() {
        assert!(confirms("y", None));
        assert!(confirms(" Yes\n", None));
        assert!(!confirms("", None));
        assert!(!confirms("n", None));
        assert!(!confirms("12", None));
        assert!(confirms("12", Some(12)));
        assert!(confirms(" 12 \n", Some(12)));
        assert!(confirms("１２", Some(12)));
        for no in ["y", "yes", "", "11", "012", "+12", "12 y", "1 2", "１１"] {
            assert!(!confirms(no, Some(12)), "{no:?}");
        }
    }

    /// What goes, how much it frees, and when `y` is not enough: worked out without
    /// touching the disk.
    #[test]
    fn the_plan_says_what_goes_and_what_to_type() {
        let (dir, ids) = config(12);
        let fav = dir.path().join("favorites.json");
        mark(&fav, &ids[..1]);
        let mut m = load(dir.path());
        m.running.insert(ids[11].clone());
        let all = sessions(&m);
        let size = |v: &[&Session]| v.iter().map(|s| s.total_size()).sum::<u64>();

        // Nine idle sessions, none a favorite: `y` will do.
        let nine: Vec<&Session> = all
            .iter()
            .copied()
            .filter(|s| s.id != ids[0] && s.id != ids[11])
            .take(9)
            .collect();
        let plan = plan_delete(&m, &nine, &[]);
        assert_eq!(plan.sessions.len(), 9);
        assert!(plan.running.is_empty());
        assert_eq!(
            (plan.favorites, plan.size, plan.typed),
            (0, size(&nine), None)
        );
        // A tenth makes it the count.
        let ten: Vec<&Session> = all
            .iter()
            .copied()
            .filter(|s| s.id != ids[0] && s.id != ids[11])
            .take(10)
            .collect();
        assert_eq!(plan_delete(&m, &ten, &[]).typed, Some(10));
        // One favorite alone: its count.
        let favorite: Vec<&Session> = all.iter().copied().filter(|s| s.id == ids[0]).collect();
        let plan = plan_delete(&m, &favorite, &[]);
        assert_eq!((plan.favorites, plan.typed), (1, Some(1)));
        // A running session is set apart and counts for nothing.
        let plan = plan_delete(&m, &all, &[]);
        assert_eq!(plan.running.len(), 1);
        assert_eq!(plan.running[0].id, ids[11]);
        assert_eq!(plan.sessions.len(), 11);
        assert_eq!(plan.size, size(&plan.sessions));
        assert_eq!(plan.typed, Some(11));
        let running_only: Vec<&Session> = all.iter().copied().filter(|s| s.id == ids[11]).collect();
        assert!(plan_delete(&m, &running_only, &[]).is_empty());
    }

    /// When the favorites file cannot be read, no one knows which are favorites: every
    /// delete asks for the count, and the list says why.
    #[test]
    fn an_unreadable_favorites_file_makes_it_the_count() {
        let (dir, ids) = config(1);
        let fav = dir.path().join("favorites.json");
        // Marked, then the file got a trailing comma (a hand edit).
        fs::write(
            &fav,
            format!(r#"{{"version":1,"sessions":["{}",]}}"#, ids[0]),
        )
        .unwrap();
        let m = load(dir.path());
        assert!(m.favorites.problem().is_some());
        let picked = sessions(&m);
        let plan = plan_delete(&m, &picked, &[]);
        assert!(plan.favorites_unknown);
        assert_eq!((plan.favorites, plan.typed), (0, Some(1)));

        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Unchanged));
        assert!(transcript(dir.path(), &ids[0]).exists());
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("1".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(!transcript(dir.path(), &ids[0]).exists());
        // The file is left as it was, to be fixed by hand.
        assert!(fs::read_to_string(&fav).unwrap().contains(",]"));
    }

    /// With every project shown, each line of the list names its project; within one
    /// project, it would only repeat the header.
    #[test]
    fn the_list_names_projects_with_all_projects() {
        let dir = fixture::config();
        let c = dir.path();
        for all in [true, false] {
            let m = fixture::model(c, all);
            let picked = sessions(&m);
            let leftovers: Vec<&LeftoverItem> = m.leftovers.iter().collect();
            let lines = plan_lines(&m, &plan_delete(&m, &picked, &leftovers));
            for s in &picked {
                let line = lines.iter().find(|l| l.contains(&s.id[..8])).unwrap();
                let label = project_label(m.find(&s.id).unwrap().1);
                assert_eq!(line.ends_with(&format!("  · {label}")), all, "{line}");
            }
            for item in &leftovers {
                let line = lines.iter().find(|l| l.contains(&item.id()[..8])).unwrap();
                let label = format!("  · {}", item.project_label());
                assert_eq!(line.ends_with(&label), all, "{line}");
            }
            if all {
                // Leftovers of no known project say so.
                assert!(lines.iter().any(|l| l.ends_with(lang().unknown_project())));
            }
        }
    }

    #[test]
    fn leftovers_count_toward_the_plan() {
        let dir = fixture::config();
        let m = fixture::model(dir.path(), true);
        let leftovers: Vec<&LeftoverItem> = m.leftovers.iter().collect();
        let plan = plan_delete(&m, &[], &leftovers);
        assert!(plan.sessions.is_empty() && !plan.is_empty());
        assert_eq!(plan.size, m.leftover_bytes());
        assert_eq!(plan.typed, None);
        let mut many = leftovers.clone();
        while many.len() < TYPE_COUNT_FROM {
            many.extend(leftovers.iter().copied());
        }
        many.truncate(TYPE_COUNT_FROM);
        assert_eq!(plan_delete(&m, &[], &many).typed, Some(TYPE_COUNT_FROM));
    }

    #[test]
    fn a_few_go_with_y_after_a_question_with_count_and_size() {
        let l = lang();
        let (dir, ids) = config(9);
        let m = load(dir.path());
        let picked = sessions(&m);
        assert_eq!(picked.len(), 9);
        let size = human_size(picked.iter().map(|s| s.total_size()).sum());
        let mut asked = Vec::new();
        for no in ["", "n", "no", "9"] {
            let out = confirm_and_delete_with(&m, &picked, &[], |q| {
                asked.push(q.to_string());
                Ok(Some(no.into()))
            });
            assert!(matches!(out.unwrap(), Outcome::Unchanged));
        }
        assert!(ids.iter().all(|id| transcript(dir.path(), id).exists()));
        assert_eq!(asked[0], l.confirm_delete(&l.delete_what(9, 0), &size));
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(ids.iter().all(|id| !transcript(dir.path(), id).exists()));
    }

    #[test]
    fn ten_at_once_need_the_count_typed() {
        let l = lang();
        let (dir, ids) = config(10);
        let m = load(dir.path());
        let picked = sessions(&m);
        let size = human_size(picked.iter().map(|s| s.total_size()).sum());
        let mut asked = Vec::new();
        for no in ["y", "yes", "", "9", "11", "１１"] {
            let out = confirm_and_delete_with(&m, &picked, &[], |q| {
                asked.push(q.to_string());
                Ok(Some(no.into()))
            });
            assert!(matches!(out.unwrap(), Outcome::Unchanged), "{no:?}");
        }
        assert!(ids.iter().all(|id| transcript(dir.path(), id).exists()));
        assert_eq!(
            asked[0],
            l.confirm_delete_typed(&l.delete_what(10, 0), &size, 10)
        );
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("１０\n".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(ids.iter().all(|id| !transcript(dir.path(), id).exists()));
    }

    #[test]
    fn a_favorite_needs_the_count_and_is_unmarked_once_deleted() {
        let (dir, ids) = config(2);
        let fav = dir.path().join("favorites.json");
        mark(&fav, &ids[..1]);
        let m = load(dir.path());
        let picked: Vec<&Session> = sessions(&m)
            .into_iter()
            .filter(|s| s.id == ids[0])
            .collect();
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Unchanged));
        assert!(transcript(dir.path(), &ids[0]).exists());
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("1".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(!transcript(dir.path(), &ids[0]).exists());
        assert!(transcript(dir.path(), &ids[1]).exists());
        assert!(!Favorites::load(&fav).contains(&ids[0]));
    }

    #[test]
    fn stdin_closed_deletes_nothing() {
        let (dir, ids) = config(1);
        let m = load(dir.path());
        let out = confirm_and_delete_with(&m, &sessions(&m), &[], |_| Ok(None));
        assert!(matches!(out.unwrap(), Outcome::Quit));
        assert!(transcript(dir.path(), &ids[0]).exists());
    }

    /// Picked leftovers share the question; without sessions to delete, no other
    /// leftover goes. The prompt history is never touched.
    #[test]
    fn picked_leftovers_go_with_the_same_answer() {
        let l = lang();
        let dir = fixture::config();
        let c = dir.path();
        let history = fs::read(c.join("history.jsonl")).unwrap();
        let m = fixture::model(c, true);
        let a = m.leftovers.iter().find(|i| i.id() == fixture::A).unwrap();
        let out = confirm_and_delete_with(&m, &[], &[a], |_| Ok(Some("n".into())));
        assert!(matches!(out.unwrap(), Outcome::Unchanged));
        assert!(a.leftover.parts.iter().all(|p| p.path.exists()));

        let mut asked = Vec::new();
        let out = confirm_and_delete_with(&m, &[], &[a], |q| {
            asked.push(q.to_string());
            Ok(Some("y".into()))
        });
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert_eq!(
            asked,
            [l.confirm_delete(&l.delete_what(0, 1), &human_size(3000))]
        );
        assert!(a.leftover.parts.iter().all(|p| !p.path.exists()));
        for other in m.leftovers.iter().filter(|i| i.id() != fixture::A) {
            assert!(other.leftover.parts.iter().all(|p| p.path.exists()));
        }
        assert!(sessions(&m)[0].path.exists());
        assert_eq!(fs::read(c.join("history.jsonl")).unwrap(), history);
    }

    /// Deleting a session takes its own data only: leftovers stay until picked, in
    /// this project or any other, and the question counts only what was picked.
    #[test]
    fn deleting_a_session_leaves_the_leftovers_alone() {
        let l = lang();
        let dir = fixture::config();
        let c = dir.path();
        let history = fs::read(c.join("history.jsonl")).unwrap();
        // Many leftovers of other projects, not in this project's list.
        for i in 0..12 {
            let id = format!("dddddddd-0000-4000-8000-{i:012x}");
            fixture::old_dir(&c.join("file-history").join(id), 1 << 10);
        }
        let before = crate::claude::delete::find_leftovers(c).unwrap();
        assert_eq!(before.len(), 15);
        let m = fixture::model(c, false);
        assert_eq!(m.leftovers.len(), 1, "only one in this project");
        let picked = sessions(&m);
        let size = human_size(picked[0].total_size());
        let mut asked = Vec::new();
        let out = confirm_and_delete_with(&m, &picked, &[], |q| {
            asked.push(q.to_string());
            Ok(Some("y".into()))
        });
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert_eq!(asked, [l.confirm_delete(&l.delete_what(1, 0), &size)]);
        assert!(!picked[0].path.exists());
        assert_eq!(crate::claude::delete::find_leftovers(c).unwrap(), before);
        assert_eq!(fs::read(c.join("history.jsonl")).unwrap(), history);
    }

    /// Sessions in a project directory that is a symlink are listed, and their data is
    /// not taken for leftovers: deleting another session leaves it alone.
    #[test]
    fn data_of_sessions_in_a_symlinked_project_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("config");
        let elsewhere = dir.path().join("elsewhere/-w-sym");
        let live = "0123abcd-0000-4000-8000-0000000000aa";
        let other = "0123abcd-0000-4000-8000-0000000000bb";
        let line = r#"{"type":"user","cwd":"/w/app","message":{"content":"hi"}}"#;
        for (p, id) in [(&elsewhere, live), (&c.join("projects/-w-app"), other)] {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
        }
        std::os::unix::fs::symlink(&elsewhere, c.join("projects/-w-sym")).unwrap();
        let history = c.join("file-history").join(live);
        fixture::old_dir(&history, 100);
        let fav = dir.path().join("favorites.json");
        let m = Model::load_test(c.clone(), "/w/app".into(), true, &fav).unwrap();
        assert!(m.find(live).is_some());
        let leftovers = crate::claude::delete::find_leftovers(&c).unwrap();
        assert!(leftovers.iter().all(|l| l.id != live));

        let picked = [m.find(other).unwrap().0];
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(!c.join(format!("projects/-w-app/{other}.jsonl")).exists());
        assert!(history.join("f").exists());
        assert!(elsewhere.join(format!("{live}.jsonl")).exists());
    }

    /// A session continued after the list was made is not the one confirmed: it stays,
    /// and nothing counts as deleted.
    #[test]
    fn a_session_changed_since_listed_is_kept() {
        let (dir, ids) = config(2);
        let m = load(dir.path());
        let changed = transcript(dir.path(), &ids[0]);
        let mut text = fs::read_to_string(&changed).unwrap();
        text += "{\"type\":\"user\",\"message\":{\"content\":\"new work\"}}\n";
        fs::write(&changed, text).unwrap();
        let picked: Vec<&Session> = sessions(&m)
            .into_iter()
            .filter(|s| s.id == ids[0])
            .collect();
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Unchanged));
        assert!(changed.exists());
        // The other one, as listed, still goes.
        let picked: Vec<&Session> = sessions(&m)
            .into_iter()
            .filter(|s| s.id == ids[1])
            .collect();
        let out = confirm_and_delete_with(&m, &picked, &[], |_| Ok(Some("y".into())));
        assert!(matches!(out.unwrap(), Outcome::Deleted));
        assert!(!transcript(dir.path(), &ids[1]).exists());
    }

    #[test]
    fn unmarking_two_favorites_asks_first_default_no() {
        let l = lang();
        let (dir, ids) = config(3);
        let fav = dir.path().join("favorites.json");
        mark(&fav, &ids[..2]);
        let m = load(dir.path());
        let two = &ids[..2];
        for no in ["", "n", "2"] {
            let out = toggle_favorites_with(&m, two, |q| {
                assert_eq!(q, l.confirm_unfavorite());
                Ok(Some(no.into()))
            });
            assert_eq!(out.unwrap(), Marked::Cancelled);
        }
        let saved = Favorites::load(&fav);
        assert!(two.iter().all(|id| saved.contains(id)));
        assert_eq!(
            toggle_favorites_with(&m, two, |_| Ok(None)).unwrap(),
            Marked::Quit
        );
        let out = toggle_favorites_with(&m, two, |_| Ok(Some("y".into())));
        assert_eq!(out.unwrap(), Marked::Done);
        let saved = Favorites::load(&fav);
        assert!(two.iter().all(|id| !saved.contains(id)));
    }

    #[test]
    fn marking_or_unmarking_one_does_not_ask() {
        let (dir, ids) = config(3);
        let fav = dir.path().join("favorites.json");
        mark(&fav, &ids[..1]);
        let m = load(dir.path());
        // The same session picked twice (in the favorites block and in its project)
        // is one.
        let twice = [ids[0].clone(), ids[0].clone()];
        assert_eq!(
            toggle_favorites_with(&m, &twice, never).unwrap(),
            Marked::Done
        );
        assert!(!Favorites::load(&fav).contains(&ids[0]));

        mark(&fav, &ids[..1]);
        let m = load(dir.path());
        assert_eq!(
            toggle_favorites_with(&m, &ids[..2], never).unwrap(),
            Marked::Done
        );
        let saved = Favorites::load(&fav);
        assert!(saved.contains(&ids[0]) && saved.contains(&ids[1]));
    }

    /// Ctrl-O decides on the list as shown. If another cck marked the rest meanwhile,
    /// toggling the file as it is now would unmark them all without asking.
    #[test]
    fn never_unmarks_unasked_when_the_file_changed_meanwhile() {
        let (dir, ids) = config(2);
        let fav = dir.path().join("favorites.json");
        mark(&fav, &ids[..1]);
        let m = load(dir.path());
        mark(&fav, &ids[1..]);
        assert_eq!(
            toggle_favorites_with(&m, &ids, never).unwrap(),
            Marked::Done
        );
        let saved = Favorites::load(&fav);
        assert!(saved.contains(&ids[0]) && saved.contains(&ids[1]));
    }
}
