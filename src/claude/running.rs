//! Which sessions are currently running.
//!
//! Claude Code registers each live process in `<config>/sessions/<pid>.json`
//! (`{"pid": 123, "sessionId": "...", ...}`). A file can outlive its process after a
//! crash, so a session only counts as running if that pid is alive.

use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// One live Claude Code process (interactive or background).
#[derive(Debug, Clone, Deserialize)]
pub struct Registration {
    pub pid: i64,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Short name Claude Code shows for the process (`claude agents`).
    #[serde(default)]
    pub name: Option<String>,
    /// Set for background sessions: the id under `<config>/jobs/`.
    #[serde(rename = "jobId", default)]
    pub job_id: Option<String>,
}

/// Registrations whose process is alive.
pub fn live_registrations(config_dir: &Path) -> Vec<Registration> {
    let Ok(entries) = fs::read_dir(config_dir.join("sessions")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fs::read(&p).ok())
        .filter_map(|b| serde_json::from_slice::<Registration>(&b).ok())
        .filter(|r| pid_alive(r.pid))
        .collect()
}

pub fn running_session_ids(config_dir: &Path) -> HashSet<String> {
    live_registrations(config_dir)
        .into_iter()
        .map(|r| r.session_id)
        .collect()
}

/// True if a process with this pid exists.
///
/// Only positive pids that fit in `pid_t` are checked: `kill(0, ..)` and negative
/// pids address process groups, which would wrongly report "alive".
pub fn pid_alive(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // Signal 0 sends nothing; it only checks that the process exists and we may signal it.
    // SAFETY: kill() has no memory-safety preconditions.
    let rc = unsafe { libc::kill(pid, 0) };
    // EPERM: the process exists but belongs to another user.
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_checks() {
        assert!(pid_alive(std::process::id() as i64));
        assert!(!pid_alive(0));
        assert!(!pid_alive(-1));
        assert!(!pid_alive(i64::MAX));
    }

    #[test]
    fn reads_registrations_and_ignores_dead_or_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let me = std::process::id();
        fs::write(
            sessions.join("a.json"),
            format!(r#"{{"pid":{me},"sessionId":"alive"}}"#),
        )
        .unwrap();
        // pid 0 must never count as alive (it would address our own process group).
        fs::write(sessions.join("b.json"), r#"{"pid":0,"sessionId":"group"}"#).unwrap();
        fs::write(sessions.join("c.json"), "garbage").unwrap();
        fs::write(sessions.join("d.key"), "not json").unwrap();
        let ids = running_session_ids(dir.path());
        assert_eq!(ids, HashSet::from(["alive".to_string()]));
    }
}
