//! Leftovers in the session lists: data of sessions whose transcript is gone (see
//! [`find_leftovers`]), named after their first prompt in the prompt history when it
//! has one. They are only listed and deleted: there is nothing to resume.

use super::{Model, project_label, project_label_of};
use crate::claude::delete::{Leftover, Unreadable, find_leftovers};
use crate::claude::history::recall;
use crate::claude::session::encode_project_dir;
use crate::i18n::lang;
use crate::text::{human_size, pad_left, short_time, truncate};
use std::collections::HashSet;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::SystemTime;

/// A leftover with what is known about its session.
#[derive(Debug, Clone)]
pub struct LeftoverItem {
    pub leftover: Leftover,
    /// Label of its project (`~` for home); `None` when not known.
    pub project: Option<String>,
    /// The directory the session ran in, if known.
    pub dir: Option<String>,
    /// From the prompt history.
    pub first_prompt: Option<String>,
}

impl LeftoverItem {
    pub fn id(&self) -> &str {
        &self.leftover.id
    }

    pub fn size(&self) -> u64 {
        self.leftover.size()
    }

    pub fn modified(&self) -> SystemTime {
        self.leftover.modified()
    }

    /// The first prompt, or a placeholder.
    pub fn title(&self) -> &str {
        self.first_prompt
            .as_deref()
            .unwrap_or_else(|| lang().no_transcript())
    }

    /// The project label, or "unknown project".
    pub fn project_label(&self) -> &str {
        self.project
            .as_deref()
            .unwrap_or_else(|| lang().unknown_project())
    }
}

/// The leftovers in `model`'s scope, newest first: those of its project, or with
/// `--all-projects` all of them, including those of no known project.
/// [`Unreadable`] when transcripts could not be looked for.
pub fn load(model: &Model) -> Result<Vec<LeftoverItem>, Unreadable> {
    let found = find_leftovers(&model.config)?;
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let ids: HashSet<String> = found.iter().map(|l| l.id.clone()).collect();
    let history = recall(&model.config, &ids);
    let here = (!model.all).then(|| encode_project_dir(&model.cwd));
    let mut items: Vec<LeftoverItem> = found
        .into_iter()
        .filter_map(|leftover| {
            let recalled = history.get(&leftover.id);
            let in_history = recalled.and_then(|r| r.project.clone());
            // Its project: the directory holding its data under `projects/`, else the
            // one the history names.
            let dir_name = leftover.project_dir(&model.config);
            let encoded = dir_name.clone().or_else(|| {
                in_history
                    .as_deref()
                    .map(|p| encode_project_dir(Path::new(p)))
            });
            if let Some(here) = &here
                && encoded.as_ref() != Some(here)
            {
                return None;
            }
            let group = dir_name
                .as_deref()
                .and_then(|d| model.groups.iter().find(|g| g.project_dir == d));
            let dir = group.and_then(|g| g.cwd.clone()).or_else(|| {
                in_history.filter(|p| {
                    dir_name
                        .as_deref()
                        .is_none_or(|d| encode_project_dir(Path::new(p)) == d)
                })
            });
            let project = match (group, &dir) {
                (Some(g), _) => Some(project_label(g)),
                (None, Some(d)) => Some(project_label_of(d)),
                (None, None) => dir_name,
            };
            Some(LeftoverItem {
                first_prompt: recalled.and_then(|r| r.first_prompt.clone()),
                project,
                dir,
                leftover,
            })
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.modified()));
    Ok(items)
}

/// `MM-DD HH:MM   SIZE  ID8  project  title`, for `cck s -l`. Without `show_prompt`
/// the title is a placeholder, never the first prompt.
pub fn columns(item: &LeftoverItem, title_width: usize, show_prompt: bool) -> String {
    let title = if show_prompt {
        item.title()
    } else {
        lang().prompt_not_shown()
    };
    let mut line = format!(
        "{}  {}  {}  {}  {}",
        short_time(item.modified()),
        pad_left(&human_size(item.size()), 6),
        &item.id()[..8],
        item.project_label(),
        truncate(title, title_width)
    );
    if show_prompt && item.first_prompt.is_some() {
        line += lang().recalled_mark();
    }
    line
}

/// After the session list of `cck s -l`: the leftovers in its scope, if any, or why
/// they could not be looked for. Their first prompts are shown in a terminal only:
/// piped or redirected, a list tends to end up in files, logs or a model's context,
/// and a leftover is often a session whose transcript was deleted on purpose.
pub fn print_section(model: &Model) {
    if let Some(path) = &model.leftovers_unreadable {
        let path = project_label_of(&path.to_string_lossy());
        println!();
        println!("  {}", lang().leftovers_unreadable(&path));
        return;
    }
    if model.leftovers.is_empty() {
        return;
    }
    let show_prompt = io::stdout().is_terminal();
    println!();
    println!(
        "  {}",
        lang().leftovers_section(model.leftovers.len(), &human_size(model.leftover_bytes()))
    );
    for item in &model.leftovers {
        println!("  {}", columns(item, 60, show_prompt));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::ui::Sort;
    use std::fs;
    use std::time::Duration;

    pub const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    pub const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
    pub const C: &str = "cccccccc-0000-4000-8000-000000000003";
    pub const S: &str = "0123abcd-0000-4000-8000-00000000beef";

    fn age(path: &Path) {
        let t = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        fs::File::options()
            .read(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// A directory holding one file of `bytes` bytes, both three days old.
    pub fn old_dir(path: &Path, bytes: usize) {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("f"), "x".repeat(bytes)).unwrap();
        age(&path.join("f"));
        age(path);
    }

    /// Project `/w/app` with session `S`, and leftovers: `A` (data under that project,
    /// 3000 bytes), `B` (file snapshots, 200 bytes, known to the history as
    /// `/w/other`) and `C` (session env, 10 bytes, of no known project).
    pub fn config() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let p = c.join("projects/-w-app");
        fs::create_dir_all(&p).unwrap();
        let line = r#"{"type":"user","cwd":"/w/app","message":{"content":"hi"}}"#;
        fs::write(p.join(format!("{S}.jsonl")), format!("{line}\n")).unwrap();
        old_dir(&p.join(A), 2000);
        old_dir(&c.join("file-history").join(A), 1000);
        old_dir(&c.join("file-history").join(B), 200);
        old_dir(&c.join("session-env").join(C), 10);
        let history: String = [
            serde_json::json!({"display": "/clear", "project": "/w/app", "sessionId": A}),
            serde_json::json!({"display": "fix the login bug", "project": "/w/app", "sessionId": A}),
            serde_json::json!({"display": "notes", "project": "/w/other", "sessionId": B}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect();
        fs::write(c.join("history.jsonl"), history).unwrap();
        dir
    }

    pub fn model(config: &Path, all: bool) -> Model {
        let fav = config.join("favorites.json");
        let mut m = Model::load_test(config.to_path_buf(), "/w/app".into(), all, &fav).unwrap();
        m.load_leftovers();
        m
    }

    fn find<'a>(m: &'a Model, id: &str) -> &'a LeftoverItem {
        m.leftovers.iter().find(|i| i.id() == id).unwrap()
    }

    #[test]
    fn every_leftover_with_all_projects() {
        let dir = config();
        let m = model(dir.path(), true);
        assert_eq!(m.leftovers.len(), 3);
        let a = find(&m, A);
        assert_eq!(a.project.as_deref(), Some("/w/app"));
        assert_eq!(a.dir.as_deref(), Some("/w/app"));
        assert_eq!(a.first_prompt.as_deref(), Some("fix the login bug"));
        assert_eq!(a.size(), 3000);
        let b = find(&m, B);
        assert_eq!(b.project.as_deref(), Some("/w/other"));
        assert_eq!(b.dir.as_deref(), Some("/w/other"));
        assert_eq!(b.first_prompt.as_deref(), Some("notes"));
        let c = find(&m, C);
        assert_eq!((c.project.as_ref(), c.dir.as_ref()), (None, None));
        assert_eq!(c.title(), lang().no_transcript());
        assert_eq!(c.project_label(), lang().unknown_project());
        assert_eq!(m.leftover_bytes(), 3210);
        // Newest first.
        assert!(
            m.leftovers
                .windows(2)
                .all(|w| w[0].modified() >= w[1].modified())
        );
    }

    #[test]
    fn only_the_projects_own_leftovers_without_all_projects() {
        let dir = config();
        let m = model(dir.path(), false);
        let ids: Vec<&str> = m.leftovers.iter().map(LeftoverItem::id).collect();
        assert_eq!(ids, [A]);
        // A project known only to the history counts too.
        let fav = dir.path().join("favorites.json");
        let m = Model::load_test(dir.path().to_path_buf(), "/w/other".into(), false, &fav);
        let mut m = m.unwrap();
        m.load_leftovers();
        let ids: Vec<&str> = m.leftovers.iter().map(LeftoverItem::id).collect();
        assert_eq!(ids, [B]);
    }

    #[test]
    fn leftovers_are_found_again_on_reload_only_once_asked_for() {
        let dir = config();
        let fav = dir.path().join("favorites.json");
        let m = Model::load_test(dir.path().to_path_buf(), "/w/app".into(), true, &fav);
        let mut m = m.unwrap();
        assert!(m.leftovers.is_empty());
        m.reload().unwrap();
        assert!(m.leftovers.is_empty());
        m.load_leftovers();
        assert_eq!(m.leftovers.len(), 3);
        fs::remove_dir_all(dir.path().join("session-env").join(C)).unwrap();
        m.reload().unwrap();
        assert_eq!(m.leftovers.len(), 2);
    }

    /// When transcripts cannot be looked for (a project linked into a disk not
    /// mounted), there are no leftovers, and the header says why; once the disk is
    /// back, so are they.
    #[test]
    fn the_header_says_when_leftovers_cannot_be_looked_for() {
        let dir = config();
        let c = dir.path();
        let ext = c.join("projects/-w-ext");
        std::os::unix::fs::symlink(c.join("Volumes/ext/-w-ext"), &ext).unwrap();
        let mut m = model(c, true);
        let l = lang();
        assert!(m.leftovers.is_empty());
        assert_eq!(m.leftovers_unreadable.as_deref(), Some(ext.as_path()));
        for sort in [Sort::Time, Sort::Size] {
            m.sort = sort;
            assert!(m.counts_label().ends_with(l.leftovers_not_listed()));
        }
        fs::create_dir_all(c.join("Volumes/ext/-w-ext")).unwrap();
        m.reload().unwrap();
        assert_eq!(m.leftovers.len(), 3);
        assert_eq!(m.leftovers_unreadable, None);
        assert!(m.counts_label().ends_with(&l.leftovers_listed(3, "3K")));
    }

    #[test]
    fn the_header_counts_leftovers() {
        let dir = config();
        let mut m = model(dir.path(), true);
        let l = lang();
        assert!(m.counts_label().ends_with(&l.leftovers_hint(3)));
        m.sort = Sort::Size;
        assert!(m.counts_label().ends_with(&l.leftovers_listed(3, "3K")));
        m.leftovers.clear();
        assert!(m.counts_label().ends_with(l.sort_label(Sort::Size)));
    }

    #[test]
    fn list_columns() {
        let dir = config();
        let m = model(dir.path(), true);
        let line = columns(find(&m, A), 60, true);
        assert!(
            line.contains("aaaaaaaa  /w/app  fix the login bug"),
            "{line}"
        );
        assert!(line.ends_with(lang().recalled_mark()), "{line}");
        let line = columns(find(&m, C), 60, true);
        assert!(line.ends_with(lang().no_transcript()), "{line}");
        // Not for a terminal: a placeholder, whether there is a prompt or not.
        for id in [A, C] {
            let line = columns(find(&m, id), 60, false);
            assert!(line.ends_with(lang().prompt_not_shown()), "{line}");
            assert!(!line.contains("fix the login bug"), "{line}");
        }
    }
}
