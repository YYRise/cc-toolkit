//! Sessions to Markdown files (`cck sessions --export`, Ctrl-E in the finder): to read
//! a conversation elsewhere, or keep it once Claude Code's cleanup has deleted it.
//! Claude Code's own files are only read.

use super::{Model, display_title, project_label};
use crate::claude::parse::{Role, Turn, conversation};
use crate::claude::resume;
use crate::claude::session::{Group, Session};
use crate::i18n::lang;
use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Where exports go when no directory is given: in the current directory.
pub const DEFAULT_DIR: &str = "cck-export";

/// Put in the default directory when cck makes it. Conversations often hold
/// secrets (keys pasted in, config read back), and `cck-export` sits in whatever
/// directory cck ran in, often a repository: `git add -A` must not take them.
const GITIGNORE: &str = "# Made by cck: exported conversations may hold secrets.\n\
                         # Delete this file to let git see them.\n*\n";

/// What came of an export.
pub struct Report {
    pub dir: PathBuf,
    pub written: Vec<PathBuf>,
    /// Sessions that could not be exported: id and why.
    pub failed: Vec<(String, String)>,
    /// cck made the default directory, with its `.gitignore`.
    pub made_default: bool,
}

/// Writes one Markdown file per session into `to`, or into [`DEFAULT_DIR`] under the
/// current directory. A file of the same name is replaced: exporting a session
/// again from the same day brings its file up to date.
pub fn export(sessions: &[(&Session, &Group)], to: Option<&Path>) -> Result<Report> {
    let (dir, default) = match to {
        Some(d) => (d.to_path_buf(), false),
        None => (std::env::current_dir()?.join(DEFAULT_DIR), true),
    };
    let made_default = default && !dir.exists();
    fs::create_dir_all(&dir).with_context(|| format!("mkdir {}", dir.display()))?;
    if made_default {
        let ignore = dir.join(".gitignore");
        fs::write(&ignore, GITIGNORE).with_context(|| format!("write {}", ignore.display()))?;
    }
    let mut report = Report {
        dir,
        written: Vec::new(),
        failed: Vec::new(),
        made_default,
    };
    for &(s, g) in sessions {
        match export_one(s, g, &report.dir) {
            Ok(path) => report.written.push(path),
            Err(e) => report.failed.push((s.id.clone(), format!("{e:#}"))),
        }
    }
    Ok(report)
}

fn export_one(s: &Session, g: &Group, dir: &Path) -> Result<PathBuf> {
    let file = File::open(&s.path).with_context(|| format!("open {}", s.path.display()))?;
    let turns = conversation(BufReader::with_capacity(256 * 1024, file))
        .with_context(|| format!("read {}", s.path.display()))?;
    let started = turns.iter().find_map(|t| t.time.as_deref().and_then(local));
    let meta = Meta {
        title: display_title(s).to_string(),
        id: s.id.clone(),
        project: project_label(g),
        started: started.map(|t| t.format("%Y-%m-%d %H:%M").to_string()),
        modified: DateTime::<Local>::from(s.modified)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        resume: resume::plan(s, g.cwd.as_deref(), false).shell_command(),
        exported: format!(
            "{} (cck {})",
            Local::now().format("%Y-%m-%d %H:%M"),
            env!("CARGO_PKG_VERSION")
        ),
    };
    let day = started.unwrap_or_else(|| DateTime::<Local>::from(s.modified));
    let path = dir.join(file_name(
        &meta.title,
        &s.id,
        &day.format("%Y-%m-%d").to_string(),
    ));
    write_private(&path, markdown(&meta, &turns).as_bytes())?;
    Ok(path)
}

/// What the head of an exported file says about the session.
pub struct Meta {
    pub title: String,
    pub id: String,
    pub project: String,
    /// Time of the first message, local.
    pub started: Option<String>,
    /// Last change of the transcript, local.
    pub modified: String,
    /// Shell command that resumes the session.
    pub resume: String,
    /// When, and by which cck.
    pub exported: String,
}

/// The session's head, then each message under who wrote it and when. Messages in a
/// row from the same side are one block: Claude's reply comes as several lines of the
/// transcript, split by the tool calls between them. Rules (`---`) and bold names
/// part the blocks, not headings, which Claude's replies use themselves.
pub fn markdown(meta: &Meta, turns: &[Turn]) -> String {
    let l = lang();
    let mut out = format!("# {}\n\n", meta.title);
    out += &format!("- {}: `{}`\n", l.export_session(), meta.id);
    out += &format!("- {}: {}\n", l.preview_project(), meta.project);
    if let Some(started) = &meta.started {
        out += &format!("- {}: {started}\n", l.export_started());
    }
    out += &format!("- {}: {}\n", l.preview_modified(), meta.modified);
    out += &format!("- {}: `{}`\n", l.export_resume(), meta.resume);
    out += &format!("- {}: {}\n", l.export_exported(), meta.exported);
    let mut prev: Option<Role> = None;
    for t in turns {
        if t.summary {
            out += &format!(
                "\n---\n\n<details>\n<summary>{}</summary>\n\n{}\n\n</details>\n",
                l.export_summary(),
                t.text
            );
            prev = None;
            continue;
        }
        if prev == Some(t.role) {
            out += &format!("\n{}\n", t.text);
        } else {
            let who = match t.role {
                Role::User => l.export_user(),
                Role::Assistant => "Claude",
            };
            let when = t
                .time
                .as_deref()
                .and_then(local)
                .map(|t| format!(" · {}", t.format("%Y-%m-%d %H:%M")))
                .unwrap_or_default();
            out += &format!("\n---\n\n**{who}**{when}\n\n{}\n", t.text);
        }
        prev = Some(t.role);
    }
    out
}

/// An RFC 3339 time from the transcript, in local time.
fn local(rfc3339: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(rfc3339)
        .ok()
        .map(|t| t.with_timezone(&Local))
}

/// `2026-12-01-fix-the-login-bug-1a2b3c4d.md`: the day it started, so a folder of
/// exports sorts by time; the title, to tell them apart; the id's start, so two
/// sessions with one title do not overwrite each other.
pub fn file_name(title: &str, id: &str, day: &str) -> String {
    let id8: String = id.chars().take(8).collect();
    format!("{day}-{}-{id8}.md", slug(title))
}

/// Letters and digits of `title` (any script), with a `-` for each run of anything
/// else, at most 40 chars: safe in a file name on any system.
fn slug(title: &str) -> String {
    const MAX: usize = 40;
    let mut out = String::new();
    let mut len = 0;
    for c in title.chars() {
        if len >= MAX {
            break;
        }
        if c.is_alphanumeric() {
            out.push(c);
            len += 1;
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
            len += 1;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "session".to_string()
    } else {
        out.to_string()
    }
}

/// Writes `bytes` to `path` readable by its owner only, through a temporary file
/// renamed into place, so a failed write leaves no half file and an existing one
/// is replaced whole.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let result = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("write {}", path.display()))
}

/// What was written and what failed, for the finder and the command line.
pub fn print_report(report: &Report) {
    let l = lang();
    for path in &report.written {
        println!("  {}", path.display());
    }
    if !report.written.is_empty() {
        println!(
            "{}",
            l.exported(report.written.len(), &report.dir.display().to_string())
        );
    }
    if report.made_default {
        println!("{}", l.export_gitignore());
    }
    for (id, err) in &report.failed {
        eprintln!("{}", l.export_failed(id, err));
    }
}

/// `cck sessions --export <ID>...`: an id prefix is enough, as for `--open`. Exits
/// with status 1 when a session is not found or could not be written.
pub fn run(model: &Model, ids: &[String], to: Option<&Path>) -> Result<()> {
    let mut sessions = Vec::new();
    let mut missing = false;
    for id in ids {
        match super::open::find(model, id) {
            Ok(found) => {
                if !sessions
                    .iter()
                    .any(|(s, _): &(&Session, &Group)| s.id == found.0.id)
                {
                    sessions.push(found);
                }
            }
            Err(e) => {
                eprintln!("{e:#}");
                missing = true;
            }
        }
    }
    let failed = if sessions.is_empty() {
        false
    } else {
        let report = export(&sessions, to)?;
        print_report(&report);
        !report.failed.is_empty()
    };
    if missing || failed {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: Role, text: &str) -> Turn {
        Turn {
            role,
            time: None,
            text: text.into(),
            summary: false,
        }
    }

    fn meta() -> Meta {
        Meta {
            title: "Fix the login bug".into(),
            id: "1a2b3c4d-0000-0000-0000-000000000000".into(),
            project: "~/work/shop".into(),
            started: None,
            modified: "2026-12-01 10:00".into(),
            resume: "cd ~/work/shop && claude --resume 1a2b3c4d".into(),
            exported: "2026-12-14 09:00 (cck 0.0.0)".into(),
        }
    }

    #[test]
    fn replies_split_by_tool_calls_are_one_block() {
        let md = markdown(
            &meta(),
            &[
                turn(Role::User, "fix it"),
                turn(Role::Assistant, "Looking."),
                turn(Role::Assistant, "Fixed."),
                Turn {
                    summary: true,
                    ..turn(Role::User, "what came before")
                },
                turn(Role::User, "thanks"),
            ],
        );
        let body = md.split_once("\n---\n").unwrap().1;
        assert_eq!(body.matches("**Claude**").count(), 1);
        assert!(body.contains("Looking.\n\nFixed.\n"));
        assert!(body.contains("<details>\n<summary>"));
        assert!(body.contains("what came before\n\n</details>"));
        // The summary ends a block: who speaks next is named again.
        assert_eq!(body.matches("**").count() / 2, 3);
        assert!(md.starts_with("# Fix the login bug\n\n"));
        assert!(md.contains("`1a2b3c4d-0000-0000-0000-000000000000`"));
    }

    #[test]
    fn file_names_are_safe_and_tell_sessions_apart() {
        let id = "1a2b3c4d-0000";
        assert_eq!(
            file_name("Fix the login bug!", id, "2026-12-01"),
            "2026-12-01-Fix-the-login-bug-1a2b3c4d.md"
        );
        assert_eq!(
            file_name("修复 /tmp 下的“登录”问题", id, "2026-12-01"),
            "2026-12-01-修复-tmp-下的-登录-问题-1a2b3c4d.md"
        );
        assert_eq!(
            file_name("../..", id, "2026-12-01"),
            "2026-12-01-session-1a2b3c4d.md"
        );
        let long = file_name(&"a".repeat(100), id, "d");
        assert_eq!(long, format!("d-{}-1a2b3c4d.md", "a".repeat(40)));
    }

    #[test]
    fn files_are_written_whole_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.md");
        fs::write(&path, "old, longer content").unwrap();
        write_private(&path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // No temporary file left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
