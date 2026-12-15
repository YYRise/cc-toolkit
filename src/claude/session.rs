//! Finding sessions on disk and grouping them by project.

use super::delete::{dir_size, is_session_id};
use super::parse::summarize;
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    /// `<config>/projects/<project_dir>/<id>.jsonl`
    pub path: PathBuf,
    /// Encoded project directory name, e.g. `-Users-me-work-app`.
    pub project_dir: String,
    pub modified: SystemTime,
    /// Bytes of the transcript file.
    pub size: u64,
    /// Bytes of the session's other data: its directory beside the transcript
    /// (tool results, subagents), `file-history/<id>`, `session-env/<id>`, `tasks/<id>`.
    pub extra: u64,
    /// Custom title > AI title > first prompt; empty if none.
    pub title: String,
    /// Real working directory, read from the transcript.
    pub cwd: Option<String>,
    /// Git branch recorded in the transcript (the last one), if any.
    pub branch: Option<String>,
}

impl Session {
    /// What deleting the session frees: the transcript plus its other data.
    pub fn total_size(&self) -> u64 {
        self.size + self.extra
    }
}

pub enum Scope {
    /// Sessions of the project for this working directory.
    Project(PathBuf),
    All,
}

/// How Claude Code names a project's directory: every character that is not an ASCII
/// letter or digit becomes `-` (per character, so `/中文` becomes `---`).
pub fn encode_project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Loads sessions in `scope`, newest first. Transcripts are parsed in parallel.
pub fn load(config_dir: &Path, scope: &Scope) -> Result<Vec<Session>> {
    let projects = config_dir.join("projects");
    let dirs: Vec<PathBuf> = match scope {
        Scope::Project(cwd) => vec![projects.join(encode_project_dir(cwd))],
        Scope::All => fs::read_dir(&projects)
            .with_context(|| format!("read {}", projects.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
    };

    let mut candidates = Vec::new();
    for dir in &dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".jsonl"))
            else {
                continue;
            };
            if is_session_id(id) {
                candidates.push((id.to_string(), path.clone()));
            }
        }
    }

    let mut sessions: Vec<Session> = candidates
        .into_par_iter()
        .filter_map(|(id, path)| {
            let meta = fs::metadata(&path).ok()?;
            if !meta.is_file() {
                return None;
            }
            let summary = File::open(&path)
                .and_then(|f| summarize(BufReader::with_capacity(256 * 1024, f)))
                .unwrap_or_default();
            let extra = dir_size(&path.with_extension(""))
                + ["file-history", "session-env", "tasks"]
                    .iter()
                    .map(|d| dir_size(&config_dir.join(d).join(&id)))
                    .sum::<u64>();
            Some(Session {
                project_dir: path.parent()?.file_name()?.to_string_lossy().into_owned(),
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                size: meta.len(),
                extra,
                id,
                title: summary.title().unwrap_or_default().to_string(),
                cwd: summary.cwd,
                branch: summary.branch,
                path,
            })
        })
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.modified));
    Ok(sessions)
}

pub struct Group {
    pub project_dir: String,
    /// Real working directory of the project, if any session recorded one.
    pub cwd: Option<String>,
    pub sessions: Vec<Session>,
}

/// Groups newest-first sessions by project. Projects keep the order of their newest
/// session (most recently active first); sessions keep their order inside a group.
pub fn group_by_project(sessions: Vec<Session>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for s in sessions {
        match groups.iter_mut().find(|g| g.project_dir == s.project_dir) {
            Some(g) => {
                if g.cwd.is_none() {
                    g.cwd = s.cwd.clone();
                }
                g.sessions.push(s);
            }
            None => groups.push(Group {
                project_dir: s.project_dir.clone(),
                cwd: s.cwd.clone(),
                sessions: vec![s],
            }),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn encodes_like_claude_code() {
        assert_eq!(
            encode_project_dir(Path::new("/Users/me/work/app")),
            "-Users-me-work-app"
        );
        assert_eq!(
            encode_project_dir(Path::new("/home/me/my.app_v2")),
            "-home-me-my-app-v2"
        );
        assert_eq!(
            encode_project_dir(Path::new("/Users/me/Book/个人资料")),
            "-Users-me-Book-----"
        );
    }

    fn s(id: &str, project: &str, age_secs: u64) -> Session {
        Session {
            id: id.into(),
            path: PathBuf::new(),
            project_dir: project.into(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_secs),
            size: 0,
            extra: 0,
            title: String::new(),
            cwd: None,
            branch: None,
        }
    }

    #[test]
    fn groups_keep_recency_order() {
        let groups = group_by_project(vec![
            s("1", "a", 1),
            s("2", "b", 2),
            s("3", "a", 3),
            s("4", "c", 4),
        ]);
        let shape: Vec<(String, Vec<String>)> = groups
            .iter()
            .map(|g| {
                (
                    g.project_dir.clone(),
                    g.sessions.iter().map(|s| s.id.clone()).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                ("a".into(), vec!["1".into(), "3".into()]),
                ("b".into(), vec!["2".into()]),
                ("c".into(), vec!["4".into()]),
            ]
        );
    }

    #[test]
    fn load_reads_only_session_files() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path();
        let id = "0123abcd-0000-4000-8000-00000000beef";
        let p = c.join("projects/-w-app");
        fs::create_dir_all(p.join(id)).unwrap();
        fs::write(
            p.join(format!("{id}.jsonl")),
            concat!(r#"{"type":"ai-title","aiTitle":"T"}"#, "\n"),
        )
        .unwrap();
        fs::write(p.join(id).join("result.txt"), "12345").unwrap();
        fs::create_dir_all(c.join("file-history").join(id)).unwrap();
        fs::write(c.join("file-history").join(id).join("v1"), "123").unwrap();
        fs::write(p.join("notes.jsonl"), "").unwrap();
        fs::write(p.join("x.txt"), "").unwrap();

        let all = load(c, &Scope::All).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title, "T");
        assert_eq!(all[0].project_dir, "-w-app");
        assert_eq!(all[0].extra, 8);
        assert_eq!(all[0].total_size(), all[0].size + 8);

        let here = load(c, &Scope::Project(PathBuf::from("/w/app"))).unwrap();
        assert_eq!(here.len(), 1);
    }
}
