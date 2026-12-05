//! Deleting a session's local data.
//!
//! For session `<id>` in project dir `<p>` this removes, if present:
//! `projects/<p>/<id>.jsonl`, `projects/<p>/<id>/`, `session-env/<id>`,
//! `file-history/<id>` and `tasks/<id>`.
//!
//! Safety rules: the id must be a lowercase UUID (so no path can be built from an
//! unexpected name), the transcript must sit directly in `<config>/projects/<p>/`,
//! running sessions are re-checked right before deleting, and symlinks are removed
//! as links, never followed.

use super::running::running_session_ids;
use super::session::Session;
use anyhow::{Result, bail};
use std::fs;
use std::path::{Path, PathBuf};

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

/// Deletes the given sessions, skipping any that are running at this moment.
pub fn delete_sessions(config_dir: &Path, sessions: &[&Session]) -> Report {
    let running = running_session_ids(config_dir);
    let mut report = Report::default();
    for s in sessions {
        if running.contains(&s.id) {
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
}
