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
//! Leftovers are the same per-session paths left behind after the transcript is gone
//! (deleted by hand, or by Claude Code's own cleanup). They are listed by session
//! ([`find_leftovers`]) and removed only when asked for ([`delete_leftovers`]); see
//! [`find_orphans`] for which paths count.

use super::running::running_session_ids;
use super::session::Session;
use anyhow::{Result, bail};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::ErrorKind;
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
    /// Sessions whose transcript is not what was listed any more: kept.
    pub skipped_changed: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub freed_bytes: u64,
}

/// Deletes the given sessions, skipping any that are running at this moment, and any
/// whose transcript changed since it was listed. Both are checked for every session,
/// right before it goes: a long list gives time to resume one of its sessions after
/// the list was confirmed, and one may have been continued (and closed again) since
/// the list was made.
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
        if let Err(e) = check_session(config_dir, s) {
            report.failed.push((s.id.clone(), format!("{e:#}")));
            continue;
        }
        if changed_since_listed(s) {
            report.skipped_changed.push(s.id.clone());
            continue;
        }
        match remove_session(config_dir, s) {
            Ok(freed) => {
                report.freed_bytes += freed;
                report.deleted.push(s.id.clone());
            }
            Err(e) => report.failed.push((s.id.clone(), format!("{e:#}"))),
        }
    }
    report
}

/// Whether the transcript differs from the listed one in size or modification time
/// (written to since), or is gone.
fn changed_since_listed(session: &Session) -> bool {
    !fs::metadata(&session.path).is_ok_and(|meta| {
        meta.len() == session.size
            && meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) == session.modified
    })
}

/// Refuses an id that is not a session id, and a transcript that is not directly in a
/// project directory.
pub(super) fn check_session(config_dir: &Path, session: &Session) -> Result<()> {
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
    Ok(())
}

fn remove_session(config_dir: &Path, session: &Session) -> Result<u64> {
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

/// A path left behind by a session whose transcript no longer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub path: PathBuf,
    pub size: u64,
    /// Latest change of the path or of anything under it.
    pub modified: SystemTime,
}

/// Leftovers changed more recently than this are kept: a session that has just
/// started may not have written its transcript yet.
const ORPHAN_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

/// Where transcripts could not be looked for: `projects/` or one of its project
/// directories cannot be read, or is a symlink to nothing (into a disk not mounted,
/// say). A session whose transcript may be in there is not known to have lost it, so
/// then nothing is a leftover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable(pub PathBuf);

/// Per-session paths (`projects/<p>/<id>/`, `session-env/<id>`, `file-history/<id>`,
/// `tasks/<id>`) whose session has no transcript in any project, is not running, and
/// that nothing touched for [`ORPHAN_MIN_AGE`].
///
/// Transcripts are looked for in every project directory, symlinked ones too; if one
/// cannot be read, there are no orphans but an [`Unreadable`]. A symlinked project's
/// own `<id>/` directories are never orphans, since removing them would go through the
/// link.
pub fn find_orphans(config_dir: &Path) -> Result<Vec<Orphan>, Unreadable> {
    let running = running_session_ids(config_dir);
    find_orphans_at(config_dir, SystemTime::now(), None, &|id| {
        running.contains(id)
    })
}

/// [`find_orphans`] as of `now`, for session `only` if given, with `running` saying
/// which sessions run.
fn find_orphans_at(
    config_dir: &Path,
    now: SystemTime,
    only: Option<&str>,
    running: &dyn Fn(&str) -> bool,
) -> Result<Vec<Orphan>, Unreadable> {
    let mut transcripts = HashSet::new();
    let mut candidates = Vec::new();
    for project in list_dir(&config_dir.join("projects"))? {
        let linked = match fs::symlink_metadata(&project) {
            Ok(m) if m.is_dir() => false,
            Ok(m) if m.file_type().is_symlink() => match fs::metadata(&project) {
                Ok(target) if target.is_dir() => true,
                // A link to a file holds no transcripts.
                Ok(_) => continue,
                // A link to nothing (into a disk not mounted, say), or a loop.
                Err(_) => return Err(Unreadable(project)),
            },
            Ok(_) => continue,
            // Gone since `projects/` was listed, and its transcripts with it.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(Unreadable(project)),
        };
        for path in list_dir(&project)? {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            match name.strip_suffix(".jsonl") {
                Some(id) if is_session_id(id) => {
                    transcripts.insert(id.to_string());
                }
                _ if !linked && is_session_id(name) => {
                    candidates.push((name.to_string(), path.clone()))
                }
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
        .filter(|(id, _)| only.is_none_or(|o| o == id) && !transcripts.contains(id) && !running(id))
        .filter_map(|(_, path)| {
            let modified = newest_change(&path).filter(|t| *t <= cutoff)?;
            Some(Orphan {
                size: path_size(&path),
                path,
                modified,
            })
        })
        .collect();
    orphans.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(orphans)
}

/// The paths in `dir`, none if there is nothing at `dir`. [`Unreadable`] if it cannot
/// be read, a symlink to nothing included.
fn list_dir(dir: &Path) -> Result<Vec<PathBuf>, Unreadable> {
    let unreadable = |_: std::io::Error| Unreadable(dir.to_path_buf());
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(unreadable),
        Err(e) if e.kind() == ErrorKind::NotFound && is_missing(dir) => Ok(Vec::new()),
        Err(e) => Err(unreadable(e)),
    }
}

/// Whether nothing is at `path`, not even a symlink.
fn is_missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

/// What is left of one session whose transcript is gone: its paths that
/// [`find_orphans`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leftover {
    pub id: String,
    /// Sorted by path.
    pub parts: Vec<Orphan>,
}

impl Leftover {
    /// Bytes deleting it frees.
    pub fn size(&self) -> u64 {
        self.parts.iter().map(|p| p.size).sum()
    }

    /// Latest change of any of its paths.
    pub fn modified(&self) -> SystemTime {
        self.parts
            .iter()
            .map(|p| p.modified)
            .max()
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }

    /// The encoded name of the project directory holding its `projects/<p>/<id>/`,
    /// if it has one: the project the session belonged to.
    pub fn project_dir(&self, config_dir: &Path) -> Option<String> {
        let projects = config_dir.join("projects");
        self.parts.iter().find_map(|o| {
            let project = o.path.parent()?;
            if project.parent()? != projects {
                return None;
            }
            Some(project.file_name()?.to_string_lossy().into_owned())
        })
    }
}

/// Which of a session's places a path is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    /// `projects/<p>/<id>/`: saved tool outputs and sub-agent transcripts.
    Projects,
    SessionEnv,
    FileHistory,
    Tasks,
}

impl PartKind {
    /// The kind of `path`, one of a session's paths under `config_dir`.
    pub fn of(config_dir: &Path, path: &Path) -> Option<PartKind> {
        let top = path.strip_prefix(config_dir).ok()?.components().next()?;
        match top.as_os_str().to_str()? {
            "projects" => Some(PartKind::Projects),
            "session-env" => Some(PartKind::SessionEnv),
            "file-history" => Some(PartKind::FileHistory),
            "tasks" => Some(PartKind::Tasks),
            _ => None,
        }
    }

    /// The directory under the config dir, as in `--json`.
    pub fn name(self) -> &'static str {
        match self {
            PartKind::Projects => "projects",
            PartKind::SessionEnv => "session-env",
            PartKind::FileHistory => "file-history",
            PartKind::Tasks => "tasks",
        }
    }
}

/// [`find_orphans`] by session, sorted by id.
pub fn find_leftovers(config_dir: &Path) -> Result<Vec<Leftover>, Unreadable> {
    let mut by_id: BTreeMap<String, Vec<Orphan>> = BTreeMap::new();
    for o in find_orphans(config_dir)? {
        // The last component is the session id: see `find_orphans_at`.
        if let Some(id) = o.path.file_name().and_then(|n| n.to_str()) {
            by_id.entry(id.to_string()).or_default().push(o);
        }
    }
    Ok(by_id
        .into_iter()
        .map(|(id, parts)| Leftover { id, parts })
        .collect())
}

#[derive(Debug, Default)]
pub struct LeftoverReport {
    /// Leftovers whose paths were removed.
    pub removed: usize,
    /// Leftovers that were no longer leftovers, or not all of them, when looked up
    /// again: kept whole.
    pub skipped: Vec<String>,
    pub freed_bytes: u64,
    pub failed: Vec<(PathBuf, String)>,
}

/// Removes the given leftovers, each one whole or not at all. Each session is looked
/// up again right before its paths go: if any of them is no longer a leftover (its
/// transcript is back, it runs, something wrote to it), or transcripts cannot be
/// looked for ([`Unreadable`]), all of them are kept. Paths a
/// [`Leftover`] was not found with are never removed: what it lists is not trusted
/// as such.
pub fn delete_leftovers(config_dir: &Path, leftovers: &[&Leftover]) -> LeftoverReport {
    delete_leftovers_with(config_dir, leftovers, |id| {
        running_session_ids(config_dir).contains(id)
    })
}

/// [`delete_leftovers`] with `running` asked about each session just before deleting it.
fn delete_leftovers_with(
    config_dir: &Path,
    leftovers: &[&Leftover],
    running: impl Fn(&str) -> bool,
) -> LeftoverReport {
    let mut report = LeftoverReport::default();
    for leftover in leftovers {
        let is_running = running(&leftover.id);
        let still: HashSet<PathBuf> =
            find_orphans_at(config_dir, SystemTime::now(), Some(&leftover.id), &|_| {
                is_running
            })
            .unwrap_or_default()
            .into_iter()
            .map(|o| o.path)
            .collect();
        let whole =
            !leftover.parts.is_empty() && leftover.parts.iter().all(|o| still.contains(&o.path));
        if !whole {
            report.skipped.push(leftover.id.clone());
            continue;
        }
        let mut removed_any = false;
        for o in &leftover.parts {
            match remove_path(&o.path) {
                Ok(freed) => {
                    removed_any = true;
                    report.freed_bytes += freed;
                }
                Err(e) => report.failed.push((o.path.clone(), format!("{e:#}"))),
            }
        }
        if removed_any {
            report.removed += 1;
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

    /// Session `id` of project `-p`, as the list has it: with its transcript's size and
    /// modification time if it exists.
    fn session(config: &Path, id: &str) -> Session {
        let path = config.join("projects/-p").join(format!("{id}.jsonl"));
        let meta = fs::metadata(&path).ok();
        Session {
            id: id.to_string(),
            modified: meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH),
            size: meta.map_or(0, |m| m.len()),
            path,
            project_dir: "-p".into(),
            extra: 0,
            title: String::new(),
            cwd: None,
            branch: None,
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

        let found: Vec<PathBuf> = find_orphans(c)
            .unwrap()
            .into_iter()
            .map(|o| o.path)
            .collect();
        assert_eq!(
            found,
            vec![
                c.join(format!("file-history/{gone}")),
                c.join(format!("projects/-p/{gone}")),
                c.join(format!("session-env/{gone}")),
            ]
        );
        let sizes: u64 = find_orphans(c).unwrap().iter().map(|o| o.size).sum();
        assert_eq!(sizes, 4);

        // A recent write anywhere inside keeps the whole directory.
        fs::write(
            c.join(format!("projects/-p/{gone}/tool-results/new.txt")),
            "",
        )
        .unwrap();
        assert!(
            !find_orphans(c)
                .unwrap()
                .iter()
                .any(|o| o.path.ends_with(gone) && o.path.starts_with(c.join("projects")))
        );
    }

    const OLD: u64 = 3 * 24 * 3600;

    /// Leftover data of session `id` under `dir` (`file-history`, `session-env`,
    /// `tasks` or `projects/<p>`): a directory holding one file of `bytes` bytes,
    /// both changed `OLD` seconds ago.
    fn leftover(c: &Path, dir: &str, id: &str, bytes: usize) -> PathBuf {
        let path = c.join(dir).join(id);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("f"), "x".repeat(bytes)).unwrap();
        age(&path.join("f"), OLD);
        age(&path, OLD);
        path
    }

    /// Sets the modification time of the symlink `path` itself.
    fn age_link(path: &Path, secs: u64) {
        use std::os::unix::ffi::OsStrExt;
        let t = (SystemTime::now() - Duration::from_secs(secs))
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as libc::time_t;
        let times = [libc::timespec {
            tv_sec: t,
            tv_nsec: 0,
        }; 2];
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c` is a valid C string and `times` holds two timespecs.
        let rc = unsafe {
            libc::utimensat(
                libc::AT_FDCWD,
                c.as_ptr(),
                times.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    }

    #[test]
    fn leftovers_are_the_orphans_by_session() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        let b = "aaaaaaaa-0000-4000-8000-000000000002";
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        fs::write(c.join(format!("projects/-p/{ID}.jsonl")), "x").unwrap();
        leftover(c, "projects/-p", a, 4);
        leftover(c, "file-history", a, 3);
        leftover(c, "session-env", b, 2);
        leftover(c, "file-history", ID, 5); // has a transcript: not a leftover
        // Changed just now: kept for a day, as `find_orphans` does.
        fs::create_dir_all(c.join("tasks").join(b)).unwrap();

        let found = find_leftovers(c).unwrap();
        let ids: Vec<&str> = found.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, [a, b]);
        // The same paths as `find_orphans`, nothing more or less.
        let paths: Vec<PathBuf> = found
            .iter()
            .flat_map(|l| l.parts.iter().map(|o| o.path.clone()))
            .collect();
        let mut orphans: Vec<PathBuf> = find_orphans(c)
            .unwrap()
            .into_iter()
            .map(|o| o.path)
            .collect();
        orphans.sort();
        let mut sorted = paths.clone();
        sorted.sort();
        assert_eq!(sorted, orphans);

        assert_eq!(found[0].size(), 7);
        assert_eq!(found[0].project_dir(c).as_deref(), Some("-p"));
        assert_eq!(found[1].project_dir(c), None);
        assert_eq!(found[1].parts.len(), 1);
        let age = SystemTime::now()
            .duration_since(found[0].modified())
            .unwrap()
            .as_secs();
        assert!((OLD - 10..=OLD + 10).contains(&age), "{age}");
        assert_eq!(
            PartKind::of(c, &found[0].parts[0].path),
            Some(PartKind::FileHistory)
        );
        assert_eq!(
            PartKind::of(c, &found[0].parts[1].path),
            Some(PartKind::Projects)
        );
        assert_eq!(PartKind::of(c, Path::new("/elsewhere")), None);
    }

    #[test]
    fn deletes_only_the_leftovers_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        let b = "aaaaaaaa-0000-4000-8000-000000000002";
        leftover(c, "file-history", a, 2);
        leftover(c, "session-env", a, 1);
        leftover(c, "file-history", b, 2);
        let found = find_leftovers(c).unwrap();
        let report = delete_leftovers(c, &[&found[0]]);
        assert_eq!(report.removed, 1);
        assert_eq!(report.freed_bytes, 3);
        assert!(report.skipped.is_empty() && report.failed.is_empty());
        assert!(!c.join("file-history").join(a).exists());
        assert!(!c.join("session-env").join(a).exists());
        assert!(c.join("file-history").join(b).exists());
    }

    #[test]
    fn leftovers_are_looked_up_again_before_deleting() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let ids = [
            "aaaaaaaa-0000-4000-8000-000000000001",
            "aaaaaaaa-0000-4000-8000-000000000002",
            "aaaaaaaa-0000-4000-8000-000000000003",
            "aaaaaaaa-0000-4000-8000-000000000004",
        ];
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        for id in ids {
            leftover(c, "file-history", id, 2);
        }
        let found = find_leftovers(c).unwrap();
        assert_eq!(found.len(), 4);
        // Between the list and the delete: the second gets its transcript back, the
        // third is written to.
        fs::write(c.join(format!("projects/-p/{}.jsonl", ids[1])), "").unwrap();
        fs::write(c.join("file-history").join(ids[2]).join("new"), "").unwrap();
        // The fourth starts running once the first is gone: each session is asked
        // about right before its turn, not once for all.
        let first_gone = || !c.join("file-history").join(ids[0]).exists();
        let all: Vec<&Leftover> = found.iter().collect();
        let report = delete_leftovers_with(c, &all, |id| id == ids[3] && first_gone());
        assert_eq!(report.removed, 1);
        assert_eq!(report.skipped, [ids[1], ids[2], ids[3]]);
        assert!(!c.join("file-history").join(ids[0]).exists());
        for id in &ids[1..] {
            assert!(c.join("file-history").join(id).exists(), "{id}");
        }
    }

    #[test]
    fn a_leftover_never_removes_paths_it_was_not_found_with() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        fs::create_dir_all(c.join("projects/-p/memory")).unwrap();
        leftover(c, "file-history", a, 2);
        let found = find_leftovers(c).unwrap();

        // Parts it was not found with: the project directory, a path outside.
        let outside = tempfile::tempdir().unwrap();
        let mut forged = found[0].clone();
        for path in [c.join("projects/-p"), outside.path().to_path_buf()] {
            forged.parts.push(Orphan {
                path,
                size: 0,
                modified: SystemTime::UNIX_EPOCH,
            });
        }
        // An id that is not a session id.
        let bad = Leftover {
            id: "../projects".into(),
            parts: vec![Orphan {
                path: c.join("projects"),
                size: 0,
                modified: SystemTime::UNIX_EPOCH,
            }],
        };
        let report = delete_leftovers(c, &[&forged, &bad]);
        // Not all of the forged one's paths are leftovers: it is kept whole.
        assert_eq!(report.removed, 0);
        assert_eq!(report.skipped, [a, "../projects"]);
        assert!(c.join("file-history").join(a).exists());
        assert!(c.join("projects/-p/memory").exists());
        assert!(outside.path().exists());
        // As found, it goes.
        let report = delete_leftovers(c, &[&found[0]]);
        assert_eq!(report.removed, 1);
        assert!(!c.join("file-history").join(a).exists());
    }

    /// One of a leftover's paths is written to after the list was made: none of its
    /// paths go, not just that one.
    #[test]
    fn a_leftover_written_to_meanwhile_is_kept_whole() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        leftover(c, "file-history", a, 10);
        leftover(c, "session-env", a, 10);
        let found = find_leftovers(c).unwrap();
        assert_eq!(found[0].parts.len(), 2);
        fs::write(c.join("session-env").join(a).join("new"), "").unwrap();
        let report = delete_leftovers(c, &[&found[0]]);
        assert_eq!(report.removed, 0);
        assert_eq!(report.skipped, [a]);
        assert!(c.join("session-env").join(a).exists());
        assert!(c.join("file-history").join(a).join("f").exists());
    }

    #[test]
    fn a_symlinked_leftover_goes_as_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("precious"), "keep me").unwrap();
        fs::create_dir_all(c.join("session-env")).unwrap();
        let link = c.join("session-env").join(a);
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        age_link(&link, OLD);

        let found = find_leftovers(c).unwrap();
        assert_eq!(found.len(), 1);
        // A link holds nothing of its own.
        assert_eq!(found[0].size(), 0);
        let report = delete_leftovers(c, &[&found[0]]);
        assert_eq!(report.removed, 1);
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("precious")).unwrap(),
            "keep me"
        );
    }

    /// A project directory that is a symlink: its transcripts count, so its sessions'
    /// data is no leftover, and its own `<id>/` directories are never leftovers, since
    /// removing them would go through the link.
    #[test]
    fn a_symlinked_project_counts_but_is_not_entered() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("config");
        let elsewhere = dir.path().join("elsewhere/-w-sym");
        let live = "aaaaaaaa-0000-4000-8000-000000000001";
        let gone = "aaaaaaaa-0000-4000-8000-000000000002";
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join(format!("{live}.jsonl")), "x").unwrap();
        leftover(dir.path(), "elsewhere/-w-sym", gone, 1);
        fs::create_dir_all(c.join("projects")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, c.join("projects/-w-sym")).unwrap();
        leftover(&c, "file-history", live, 1);
        leftover(&c, "file-history", gone, 1);

        let found = find_leftovers(&c).unwrap();
        let ids: Vec<&str> = found.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, [gone]);
        let paths: Vec<&Path> = found[0].parts.iter().map(|o| o.path.as_path()).collect();
        assert_eq!(paths, [c.join("file-history").join(gone)]);
    }

    /// Keeps `path` unreadable while alive.
    struct Locked<'a>(&'a Path);

    impl<'a> Locked<'a> {
        /// `None` when permissions are not enforced (as for root).
        fn new(path: &'a Path) -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
            let lock = Locked(path);
            fs::read_dir(path).is_err().then_some(lock)
        }
    }

    impl Drop for Locked<'_> {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
        }
    }

    /// A project directory that cannot be read hides its transcripts: then nothing is
    /// a leftover, neither in the list nor when looked up again before deleting.
    #[test]
    fn an_unreadable_project_means_no_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        let locked = c.join("projects/-locked");
        fs::create_dir_all(&locked).unwrap();
        leftover(c, "file-history", a, 2);
        let found = find_leftovers(c).unwrap();
        assert_eq!(found.len(), 1);

        let Some(_lock) = Locked::new(&locked) else {
            eprintln!("skipped: permissions are not enforced here");
            return;
        };
        let unreadable = Some(Unreadable(locked.clone()));
        assert_eq!(find_orphans(c).err(), unreadable);
        assert_eq!(find_leftovers(c).err(), unreadable);
        let report = delete_leftovers(c, &[&found[0]]);
        assert_eq!(report.removed, 0);
        assert_eq!(report.skipped, [a]);
        assert!(c.join("file-history").join(a).exists());
    }

    /// A project directory that is a symlink to nothing, as into a disk not mounted now,
    /// may hold transcripts: then nothing is a leftover, neither in the list nor when
    /// looked up again before deleting. The same goes for a link loop, and for
    /// `projects/` itself as a link to nothing. A link to a file holds no transcripts,
    /// and with no `projects/` at all there are none.
    #[test]
    fn a_link_to_nothing_means_no_leftovers() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("config");
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        fs::create_dir_all(c.join("projects/-w-app")).unwrap();
        leftover(&c, "file-history", a, 2);
        leftover(&c, "session-env", a, 2);
        fs::write(dir.path().join("file"), "").unwrap();
        symlink(dir.path().join("file"), c.join("projects/-f")).unwrap();
        let found = find_leftovers(&c).unwrap();
        assert_eq!(found.len(), 1);

        // The disk holding a project is not mounted: the session may be one of its.
        let ext = c.join("projects/-w-ext");
        symlink(dir.path().join("Volumes/ext/-w-ext"), &ext).unwrap();
        assert_eq!(find_leftovers(&c).err(), Some(Unreadable(ext.clone())));
        let report = delete_leftovers(&c, &[&found[0]]);
        assert_eq!(report.removed, 0);
        assert_eq!(report.skipped, [a]);
        for part in ["file-history", "session-env"] {
            assert!(c.join(part).join(a).join("f").exists(), "{part}");
        }
        fs::remove_file(&ext).unwrap();

        let looped = c.join("projects/-loop");
        symlink(&looped, &looped).unwrap();
        assert_eq!(find_leftovers(&c).err(), Some(Unreadable(looped.clone())));
        fs::remove_file(&looped).unwrap();

        // All of `projects/` on that disk.
        let projects = c.join("projects");
        fs::rename(&projects, dir.path().join("projects-moved")).unwrap();
        symlink(dir.path().join("Volumes/ext/projects"), &projects).unwrap();
        assert_eq!(find_leftovers(&c).err(), Some(Unreadable(projects.clone())));
        fs::remove_file(&projects).unwrap();
        assert_eq!(find_leftovers(&c).unwrap(), found);
    }

    /// A transcript written to after the list was made (same size or not), or gone, is
    /// not the session that was confirmed: it is kept.
    #[test]
    fn a_session_changed_since_listed_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let ids = [
            "aaaaaaaa-0000-4000-8000-000000000001",
            "aaaaaaaa-0000-4000-8000-000000000002",
            "aaaaaaaa-0000-4000-8000-000000000003",
            "aaaaaaaa-0000-4000-8000-000000000004",
        ];
        fs::create_dir_all(c.join("projects/-p")).unwrap();
        for id in ids {
            fs::write(c.join(format!("projects/-p/{id}.jsonl")), "x\n").unwrap();
            age(&c.join(format!("projects/-p/{id}.jsonl")), OLD);
            fs::create_dir_all(c.join("file-history").join(id)).unwrap();
        }
        let listed: Vec<Session> = ids.iter().map(|id| session(c, id)).collect();
        let path = |i: usize| c.join(format!("projects/-p/{}.jsonl", ids[i]));
        // Grown; same size but written to; gone. The last one is as listed.
        fs::write(path(0), "x\nmore\n").unwrap();
        fs::write(path(1), "y\n").unwrap();
        fs::remove_file(path(2)).unwrap();

        let all: Vec<&Session> = listed.iter().collect();
        let report = delete_sessions_with(c, &all, |_| false);
        assert_eq!(report.skipped_changed, ids[..3]);
        assert_eq!(report.deleted, [ids[3]]);
        assert!(report.failed.is_empty());
        for i in 0..2 {
            assert!(path(i).exists());
        }
        for id in &ids[..3] {
            assert!(c.join("file-history").join(id).exists(), "{id}");
        }
        assert!(!path(3).exists());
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
