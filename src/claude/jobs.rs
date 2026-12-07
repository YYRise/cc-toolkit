//! Background sessions (`claude --bg`), the ones `claude agents` lists.
//!
//! Each has `<config>/jobs/<id>/state.json` and `timeline.jsonl`. Both are internal to
//! Claude Code, so they are read defensively: every field is optional and broken files
//! are skipped. Listing reads the files directly (`claude agents --json` takes about a
//! second and says less); acting on a job goes through the CLI (`claude attach`,
//! `stop`, `rm`), which owns the bookkeeping.

use super::running::Registration;
use chrono::{DateTime, Local};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Stopped and waiting: for you, for a permission, for a rate limit to reset.
    Blocked,
    Working,
    Done,
    Other,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub state: State,
    /// The state word as written, shown for states this version does not know.
    pub raw_state: String,
    pub name: String,
    /// One line on where it is.
    pub detail: Option<String>,
    /// What it is waiting for, when blocked.
    pub needs: Option<String>,
    pub suggested_reply: Option<String>,
    /// The task it was started with.
    pub intent: Option<String>,
    pub cwd: Option<String>,
    pub tokens: Option<u64>,
    pub created: Option<DateTime<Local>>,
    pub updated: Option<DateTime<Local>>,
    /// Pid of its live Claude Code process; `None` when the process has exited.
    pub pid: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StateFile {
    state: Option<String>,
    name: Option<String>,
    detail: Option<String>,
    needs: Option<String>,
    suggested_reply: Option<String>,
    intent: Option<String>,
    cwd: Option<String>,
    tokens: Option<u64>,
    created_at: Option<String>,
    updated_at: Option<String>,
}

/// Every background session, those that need you first, then newest first.
pub fn load(config_dir: &Path, live: &[Registration]) -> Vec<Job> {
    let Ok(entries) = fs::read_dir(config_dir.join("jobs")) else {
        return Vec::new();
    };
    let mut jobs: Vec<Job> = entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.to_string();
            if !is_job_id(&id) {
                return None;
            }
            let bytes = fs::read(e.path().join("state.json")).ok()?;
            let s: StateFile = serde_json::from_slice(&bytes).ok()?;
            let raw_state = s.state.unwrap_or_default();
            Some(Job {
                state: match raw_state.as_str() {
                    "blocked" => State::Blocked,
                    "working" => State::Working,
                    "done" => State::Done,
                    _ => State::Other,
                },
                raw_state,
                name: s
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| id.clone()),
                detail: non_empty(s.detail),
                needs: non_empty(s.needs),
                suggested_reply: non_empty(s.suggested_reply),
                intent: non_empty(s.intent),
                cwd: non_empty(s.cwd),
                tokens: s.tokens,
                created: s.created_at.as_deref().and_then(parse_time),
                updated: s.updated_at.as_deref().and_then(parse_time),
                pid: live
                    .iter()
                    .find(|r| r.job_id.as_deref() == Some(id.as_str()))
                    .map(|r| r.pid),
                id,
            })
        })
        .collect();
    jobs.sort_by(|a, b| a.state.cmp(&b.state).then(b.updated.cmp(&a.updated)));
    jobs
}

/// Job ids are short lowercase hex (`4595d5f2`). Checked before an id becomes a path
/// or a command argument.
pub fn is_job_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.trim().is_empty())
}

fn parse_time(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Local))
}

/// One entry of a job's timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub at: Option<DateTime<Local>>,
    pub state: String,
    pub detail: String,
}

#[derive(Deserialize)]
struct EventLine {
    at: Option<String>,
    state: Option<String>,
    detail: Option<String>,
}

/// The last `n` timeline entries, oldest first. Reads only the end of the file.
pub fn timeline(config_dir: &Path, id: &str, n: usize) -> Vec<Event> {
    const TAIL: u64 = 64 * 1024;
    if !is_job_id(id) {
        return Vec::new();
    }
    let Ok(mut f) = File::open(config_dir.join("jobs").join(id).join("timeline.jsonl")) else {
        return Vec::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(TAIL);
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0); // probably cut in the middle
    }
    let mut events: Vec<Event> = lines
        .iter()
        .rev()
        .filter_map(|l| serde_json::from_str::<EventLine>(l).ok())
        .filter_map(|e| {
            Some(Event {
                at: e.at.as_deref().and_then(parse_time),
                state: e.state.unwrap_or_default(),
                detail: e.detail.filter(|d| !d.trim().is_empty())?,
            })
        })
        .take(n)
        .collect();
    events.reverse();
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_job(root: &Path, id: &str, json: &str) {
        let dir = root.join("jobs").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("state.json"), json).unwrap();
    }

    #[test]
    fn loads_jobs_blocked_first_and_skips_bad_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_job(
            root,
            "aaaa0001",
            r#"{"state":"done","name":"old","updatedAt":"2026-12-01T00:00:00Z"}"#,
        );
        write_job(
            root,
            "aaaa0002",
            r#"{"state":"blocked","name":"needs me","needs":"! run this","tokens":null,
                "updatedAt":"2026-11-01T00:00:00Z","unknown":{"x":1}}"#,
        );
        write_job(
            root,
            "aaaa0003",
            r#"{"state":"done","name":"","detail":"  ","updatedAt":"2026-12-05T00:00:00Z"}"#,
        );
        write_job(root, "aaaa0004", r#"{"state":"paused"}"#);
        write_job(root, "aaaa0005", "not json");
        write_job(root, "BAD..ID", r#"{"state":"done"}"#);
        let live = vec![Registration {
            pid: std::process::id() as i64,
            session_id: "s".into(),
            name: None,
            job_id: Some("aaaa0002".into()),
        }];
        let jobs = load(root, &live);
        let ids: Vec<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
        assert_eq!(ids, ["aaaa0002", "aaaa0003", "aaaa0001", "aaaa0004"]);
        assert_eq!(jobs[0].needs.as_deref(), Some("! run this"));
        assert_eq!(jobs[0].tokens, None);
        assert!(jobs[0].pid.is_some());
        assert_eq!(jobs[1].name, "aaaa0003"); // empty name falls back to the id
        assert_eq!(jobs[1].detail, None);
        assert!(jobs[1].pid.is_none());
        assert_eq!(
            (jobs[3].state, jobs[3].raw_state.as_str()),
            (State::Other, "paused")
        );
    }

    #[test]
    fn reads_the_last_timeline_entries() {
        let dir = tempfile::tempdir().unwrap();
        let job = dir.path().join("jobs").join("aaaa0001");
        fs::create_dir_all(&job).unwrap();
        let mut lines = String::new();
        for i in 0..5 {
            lines += &format!(
                "{{\"at\":\"2026-12-0{}T00:00:00Z\",\"state\":\"working\",\"detail\":\"step {i}\"}}\n",
                i + 1
            );
        }
        lines += "{\"state\":\"done\",\"detail\":\"\"}\nbroken\n";
        fs::write(job.join("timeline.jsonl"), lines).unwrap();
        let events = timeline(dir.path(), "aaaa0001", 2);
        let details: Vec<&str> = events.iter().map(|e| e.detail.as_str()).collect();
        assert_eq!(details, ["step 3", "step 4"]);
        assert!(timeline(dir.path(), "../x", 2).is_empty());
    }
}
