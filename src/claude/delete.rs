//! Deleting a session's local data.
//!
//! For session `<id>` in project dir `<p>` this removes, if present:
//! `projects/<p>/<id>.jsonl`, `projects/<p>/<id>/`, `session-env/<id>`,
//! `file-history/<id>` and `tasks/<id>`.
//!
//! Safety rules: the id must be a lowercase UUID (so no path can be built from an
//! unexpected name), the transcript must sit directly in `<config>/projects/<p>/`,
//! running sessions are re-checked right before each session is deleted, and symlinks
//! are removed as links, never followed.
//!
//! Orphans are the same per-session paths left behind after the transcript is gone
//! (deleted by hand, or by Claude Code's own cleanup). They are offered for removal
//! together with a delete; see [`find_orphans`].

use super::running::running_session_ids;
use super::session::Session;
use anyhow::{Result, bail};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`, lowercase hex.
pub fn is_session_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let lens = [8, 4, 4, 4, 12];
    parts.len() == lens.len()
        && parts.iter().zip(lens).all(|(p, n)| {
            p.len() == n
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Every path that belongs to the session (existing or not).
pub fn session_paths(config_dir: &Path, session: &Session) -> Vec<PathBuf> {
    let id = &session.id;
    let mut paths = vec![session.path.clone()];
    if let Some(project) = session.path.parent() {
        paths.push(project.join(id));
    }
    for dir in ["session-env", "file-history", "tasks"] {
        paths.push(config_dir.join(dir).join(id));
    }
    paths
}

#[derive(Debug, Default)]
pub struct Report {
    pub deleted: Vec<String>,
    pub skipped_running: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub freed_bytes: u64,
}

/// Deletes the given sessions, skipping any that are running at this moment. Running
/// sessions are looked up again for every session, right before it goes: a long list
/// gives time to resume one of its sessions after the list was confirmed.
pub fn delete_sessions(config_dir: &Path, sessions: &[&Session]) -> Report {
    delete_sessions_with(config_dir, sessions, |id| {
        running_session_ids(config_dir).contains(id)
    })
}

/// [`delete_sessions`] with `running` asked about each session just before deleting it.
fn delete_sessions_with(
    config_dir: &Path,
    sessions: &[&Session],
    running: impl Fn(&str) -> bool,
) -> Report {
    let mut report = Report::default();
    for s in sessions {
        if running(&s.id) {
            report.skipped_running.push(s.id.clone());
            continue;
        }
        match delete_one(config_dir, s) {
            Ok(freed) => {
                report.freed_bytes += freed;
                report.deleted.push(s.id.clone());
            }
            Err(e) => report.failed.push((s.id.clone(), format!("{e:#}"))),
        }
    }
    report
}

fn delete_one(config_dir: &Path, session: &Session) -> Result<u64> {
    if !is_session_id(&session.id) {
        bail!("not a session id: {}", session.id);
    }
    let expected_name = format!("{}.jsonl", session.id);
    let in_projects = session
        .path
        .parent()
        .and_then(Path::parent)
        .is_some_and(|p| p == config_dir.join("projects"));
    if !in_projects
        || session
            .path
            .file_name()
            .is_none_or(|n| n != expected_name.as_str())
    {
        bail!("unexpected transcript path: {}", session.path.display());
    }
    let mut freed = 0;
    for path in session_paths(config_dir, session) {
        freed += remove_path(&path)?;
    }
    Ok(freed)
}

/// Removes a file, symlink or directory tree; returns the bytes it held.
/// Missing paths are fine. Symlinks are removed themselves, not their targets.
fn remove_path(path: &Path) -> Result<u64> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    if meta.is_dir() {
        let size = dir_size(path);
        fs::remove_dir_all(path)?;
        Ok(size)
    } else {
        fs::remove_file(path)?;
        Ok(if meta.is_file() { meta.len() } else { 0 })
    }
}

/// A session's data whose transcript no longer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub path: PathBuf,
    pub size: u64,
}

/// Leftovers changed more recently than this are kept: a session that has just
/// started may not have written its transcript yet.
const ORPHAN_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

/// Per-session paths (`projects/<p>/<id>/`, `session-env/<id>`, `file-history/<id>`,
/// `tasks/<id>`) whose session has no transcript in any project, is not running, and
/// that nothing touched for [`ORPHAN_MIN_AGE`].
pub fn find_orphans(config_dir: &Path) -> Vec<Orphan> {
    find_orphans_at(config_dir, SystemTime::now())
}

fn find_orphans_at(config_dir: &Path, now: SystemTime) -> Vec<Orphan> {
    let running = running_session_ids(config_dir);
    let mut transcripts = HashSet::new();
    let mut candidates = Vec::new();
    for project in read_dir_paths(&config_dir.join("projects")) {
        if !fs::symlink_metadata(&project).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        for path in read_dir_paths(&project) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            match name.strip_suffix(".jsonl") {
                Some(id) if is_session_id(id) => {
                    transcripts.insert(id.to_string());
                }
                _ if is_session_id(name) => candidates.push((name.to_string(), path.clone())),
                _ => {}
            }
        }
    }
    for dir in ["session-env", "file-history", "tasks"] {
        for path in read_dir_paths(&config_dir.join(dir)) {
            if let Some(id) = path.file_name().and_then(|n| n.to_str())
                && is_session_id(id)
            {
                candidates.push((id.to_string(), path.clone()));
            }
        }
    }
    let cutoff = now
        .checked_sub(ORPHAN_MIN_AGE)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut orphans: Vec<Orphan> = candidates
        .into_iter()
        .filter(|(id, path)| {
            !transcripts.contains(id)
                && !running.contains(id)
                && newest_change(path).is_some_and(|t| t <= cutoff)
        })
        .map(|(_, path)| Orphan {
            size: path_size(&path),
            path,
        })
        .collect();
    orphans.sort_by(|a, b| a.path.cmp(&b.path));
    orphans
}

#[derive(Debug, Default)]
pub struct OrphanReport {
    pub removed: usize,
    pub freed_bytes: u64,
    pub failed: Vec<(PathBuf, String)>,
}

/// Removes the given orphans. They are looked up again first, so anything that came
/// back to life since (a resumed session, a fresh write) is left alone, and only paths
/// this module built itself are ever removed.
pub fn delete_orphans(config_dir: &Path, orphans: &[Orphan]) -> OrphanReport {
    let still: HashSet<PathBuf> = find_orphans(config_dir)
        .into_iter()
        .map(|o| o.path)
        .collect();
    let mut report = OrphanReport::default();
    for o in orphans.iter().filter(|o| still.contains(&o.path)) {
        match remove_path(&o.path) {
            Ok(freed) => {
                report.removed += 1;
                report.freed_bytes += freed;
            }
            Err(e) => report.failed.push((o.path.clone(), format!("{e:#}"))),
        }
    }
    report
}

fn read_dir_paths(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// Bytes held by a file or directory tree; symlinks count as nothing.
fn path_size(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => dir_size(path),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

/// Latest modification time of `path` or anything under it, without following
/// symlinks. `None` if it cannot be read, which keeps the path.
fn newest_change(path: &Path) -> Option<SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    let mut newest = meta.modified().ok()?;
    if meta.is_dir() {
        for child in read_dir_paths(path) {
            newest = newest.max(newest_change(&child)?);
        }
    }
    Some(newest)
}

/// Total size of regular files under `path`, without following symlinks.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.path().symlink_metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    const ID: &str = "0123abcd-0000-4000-8000-00000000beef";

    fn session(config: &Path, id: &str) -> Session {
        Session {
            id: id.to_string(),
            path: config.join("projects/-p").join(format!("{id}.jsonl")),
            project_dir: "-p".into(),
            modified: SystemTime::UNIX_EPOCH,
            size: 0,
            extra: 0,
            title: String::new(),
            cwd: None,
        }
    }

    #[test]
    fn session_id_validation() {
        assert!(is_session_id(ID));
        assert!(!is_session_id("0123ABCD-0000-4000-8000-00000000beef"));
        assert!(!is_session_id("../../etc"));
        assert!(!is_session_id(""));
        assert!(!is_session_id("0123abcd-0000-4000-8000-00000000beef-x"));
    }

    #[test]
    fn deletes_all_related_data_and_keeps_other_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let other = "ffffffff-0000-4000-8000-000000000000";
        fs::create_dir_all(c.join(format!("projects/-p/{ID}/tool-results"))).unwrap();
        fs::write(c.join(format!("projects/-p/{ID}.jsonl")), "12345").unwrap();
        fs::write(
            c.join(format!("projects/-p/{ID}/tool-results/a.txt")),
            "abc",
        )
        .unwrap();
        fs::write(c.join(format!("projects/-p/{other}.jsonl")), "keep").unwrap();
        for d in ["session-env", "file-history"] {
            fs::create_dir_all(c.join(d).join(ID)).unwrap();
            fs::create_dir_all(c.join(d).join(other)).unwrap();
        }

        let s = session(c, ID);
        let report = delete_sessions(c, &[&s]);
        assert_eq!(report.deleted, vec![ID.to_string()]);
        assert_eq!(report.freed_bytes, 8);
        for p in session_paths(c, &s) {
            assert!(!p.exists(), "{} should be gone", p.display());
        }
        assert!(c.join(format!("projects/-p/{other}.jsonl")).exists());
        assert!(c.join("session-env").join(other).exists());
    }

    #[test]
    fn symlink_is_removed_without_touching_target() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("precious"), "x").unwrap();
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        fs::write(c.join(format!("projects/-p/{ID}.jsonl")), "").unwrap();
        fs::create_dir_all(c.join("session-env")).unwrap();
        std::os::unix::fs::symlink(outside.path(), c.join("session-env").join(ID)).unwrap();

        let report = delete_sessions(c, &[&session(c, ID)]);
        assert_eq!(report.deleted.len(), 1);
        assert!(!c.join("session-env").join(ID).exists());
        assert!(outside.path().join("precious").exists());
    }

    #[test]
    fn refuses_bad_id_or_path() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let mut bad = session(c, "not-a-uuid");
        let report = delete_sessions(c, &[&bad]);
        assert_eq!(report.failed.len(), 1);

        bad = session(c, ID);
        bad.path = c.join(format!("elsewhere/{ID}.jsonl"));
        let report = delete_sessions(c, &[&bad]);
        assert_eq!(report.failed.len(), 1);
    }

    /// Sets the modification time of `path` to `secs` seconds before now.
    fn age(path: &Path, secs: u64) {
        let t = SystemTime::now() - Duration::from_secs(secs);
        fs::File::options()
            .read(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn finds_only_old_leftovers_of_missing_transcripts() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let gone = "aaaaaaaa-0000-4000-8000-000000000001";
        let fresh = "aaaaaaaa-0000-4000-8000-000000000002";
        let alive = ID; // has a transcript
        let old = 3 * 24 * 3600;
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        fs::write(c.join(format!("projects/-p/{alive}.jsonl")), "x").unwrap();
        fs::create_dir_all(c.join(format!("projects/-p/{gone}/tool-results"))).unwrap();
        fs::write(
            c.join(format!("projects/-p/{gone}/tool-results/r.txt")),
            "1234",
        )
        .unwrap();
        fs::create_dir_all(c.join("projects/-p/memory")).unwrap();
        for d in ["session-env", "file-history"] {
            for id in [gone, fresh, alive] {
                fs::create_dir_all(c.join(d).join(id)).unwrap();
            }
        }
        fs::create_dir_all(c.join("session-env/not-a-session")).unwrap();
        for p in [
            format!("projects/-p/{gone}/tool-results/r.txt"),
            format!("projects/-p/{gone}/tool-results"),
            format!("projects/-p/{gone}"),
            format!("session-env/{gone}"),
            format!("file-history/{gone}"),
            format!("session-env/{alive}"),
            "session-env/not-a-session".into(),
            "projects/-p/memory".into(),
        ] {
            age(&c.join(p), old);
        }

        let found: Vec<PathBuf> = find_orphans(c).into_iter().map(|o| o.path).collect();
        assert_eq!(
            found,
            vec![
                c.join(format!("file-history/{gone}")),
                c.join(format!("projects/-p/{gone}")),
                c.join(format!("session-env/{gone}")),
            ]
        );
        let sizes: u64 = find_orphans(c).iter().map(|o| o.size).sum();
        assert_eq!(sizes, 4);

        // A recent write anywhere inside keeps the whole directory.
        fs::write(
            c.join(format!("projects/-p/{gone}/tool-results/new.txt")),
            "",
        )
        .unwrap();
        assert!(
            !find_orphans(c)
                .iter()
                .any(|o| o.path.ends_with(gone) && o.path.starts_with(c.join("projects")))
        );
    }

    #[test]
    fn delete_orphans_rechecks_before_removing() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        let b = "aaaaaaaa-0000-4000-8000-000000000002";
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        for id in [a, b] {
            fs::create_dir_all(c.join("file-history").join(id)).unwrap();
            fs::write(c.join("file-history").join(id).join("f"), "xy").unwrap();
            age(&c.join("file-history").join(id).join("f"), 3 * 24 * 3600);
            age(&c.join("file-history").join(id), 3 * 24 * 3600);
        }
        let found = find_orphans(c);
        assert_eq!(found.len(), 2);

        // Session `b` gets its transcript back before the delete runs.
        fs::write(c.join(format!("projects/-p/{b}.jsonl")), "").unwrap();
        let report = delete_orphans(c, &found);
        assert_eq!(report.removed, 1);
        assert_eq!(report.freed_bytes, 2);
        assert!(!c.join("file-history").join(a).exists());
        assert!(c.join("file-history").join(b).exists());

        // Paths that were never found as orphans are never removed.
        let forged = Orphan {
            path: c.join("projects/-p"),
            size: 0,
        };
        assert_eq!(delete_orphans(c, &[forged]).removed, 0);
        assert!(c.join("projects/-p").exists());
    }

    #[test]
    fn running_session_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        fs::write(c.join(format!("projects/-p/{ID}.jsonl")), "x").unwrap();
        fs::create_dir_all(c.join("sessions")).unwrap();
        let me = std::process::id();
        fs::write(
            c.join("sessions/1.json"),
            format!(r#"{{"pid":{me},"sessionId":"{ID}"}}"#),
        )
        .unwrap();

        let report = delete_sessions(c, &[&session(c, ID)]);
        assert_eq!(report.skipped_running, vec![ID.to_string()]);
        assert!(c.join(format!("projects/-p/{ID}.jsonl")).exists());
    }

    /// A session resumed while the ones before it are being deleted is kept: running
    /// sessions are looked up for each session, not once for the whole list.
    #[test]
    fn running_is_checked_again_for_each_session() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let first = "aaaaaaaa-0000-4000-8000-000000000001";
        let second = "aaaaaaaa-0000-4000-8000-000000000002";
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        for id in [first, second] {
            fs::write(c.join(format!("projects/-p/{id}.jsonl")), "x").unwrap();
        }
        let (a, b) = (session(c, first), session(c, second));
        // `second` starts running once `first` is gone, i.e. after a check made up
        // front would have found it idle.
        let first_gone = || !c.join(format!("projects/-p/{first}.jsonl")).exists();
        let asked = std::cell::RefCell::new(Vec::new());
        let report = delete_sessions_with(c, &[&a, &b], |id| {
            asked.borrow_mut().push(id.to_string());
            id == second && first_gone()
        });
        assert_eq!(report.deleted, vec![first.to_string()]);
        assert_eq!(report.skipped_running, vec![second.to_string()]);
        assert!(c.join(format!("projects/-p/{second}.jsonl")).exists());
        assert_eq!(*asked.borrow(), [first, second]);
    }
}
