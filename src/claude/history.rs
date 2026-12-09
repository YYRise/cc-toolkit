//! Claude Code's prompt history, `<config>/history.jsonl`: one JSON line per prompt
//! typed (`display`, `project`, `sessionId`, `timestamp`, `pastedContents`, ...).
//!
//! Read only, to name what is left of sessions whose transcript is gone: their first
//! prompt and the directory they ran in. cck never writes this file, and takes nothing
//! from it but `display` and `project` (pasted content stays where it is). The format
//! is internal to Claude Code, so bad or unexpected lines are skipped.

use super::delete::is_session_id;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// What the history says about one session.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Recalled {
    /// The first prompt typed, whitespace collapsed; slash commands are skipped.
    pub first_prompt: Option<String>,
    /// The directory the session ran in.
    pub project: Option<String>,
}

impl Recalled {
    fn complete(&self) -> bool {
        self.first_prompt.is_some() && self.project.is_some()
    }
}

/// Lines longer than this are skipped without being held in memory.
const MAX_LINE: usize = 4 * 1024 * 1024;
/// Bytes of the history read at most, from its start. The file only grows, by one
/// line per prompt typed (a few hundred bytes, more with pasted text), so it can get
/// big. A session's first prompt is its earliest line, and the leftovers are mostly of
/// old sessions (Claude Code's cleanup takes transcripts after `cleanupPeriodDays`),
/// so the start of the file is where they are. 64 MiB holds about a quarter of a
/// million prompts and is scanned in about 0.1 s; a session not found by then gets no
/// first prompt.
const MAX_HISTORY: u64 = 64 * 1024 * 1024;
/// Chars of a first prompt kept.
const MAX_PROMPT: usize = 1000;

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    display: Option<String>,
    project: Option<String>,
}

/// What the history says about each of `ids`. Sessions it does not mention within
/// its first [`MAX_HISTORY`] bytes are missing from the map; a missing or unreadable
/// file gives an empty map.
pub fn recall(config_dir: &Path, ids: &HashSet<String>) -> HashMap<String, Recalled> {
    recall_at(&config_dir.join("history.jsonl"), ids, MAX_HISTORY)
}

/// [`recall`] from the file at `path`, reading at most its first `max_bytes`. A line
/// cut there is not valid JSON, so it is skipped.
fn recall_at(path: &Path, ids: &HashSet<String>, max_bytes: u64) -> HashMap<String, Recalled> {
    if ids.is_empty() {
        return HashMap::new();
    }
    match File::open(path) {
        Ok(f) => recall_from(BufReader::with_capacity(256 * 1024, f.take(max_bytes)), ids),
        Err(_) => HashMap::new(),
    }
}

/// Reads history lines in order (oldest first) until every session in `ids` has both
/// a first prompt and a project, or the input ends. A read error ends it too, keeping
/// what was found.
fn recall_from(mut reader: impl BufRead, ids: &HashSet<String>) -> HashMap<String, Recalled> {
    let mut found: HashMap<String, Recalled> = HashMap::new();
    let mut complete = 0;
    let mut line = Vec::with_capacity(64 * 1024);
    while let Ok(Some(whole)) = read_line_capped(&mut reader, &mut line, MAX_LINE) {
        if !whole {
            continue;
        }
        // Cheap check first: most lines are about other sessions.
        let Some(id) = session_id_of(&line).filter(|id| ids.contains(*id)) else {
            continue;
        };
        if found.get(id).is_some_and(Recalled::complete) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Entry>(&line) else {
            continue;
        };
        if entry.session_id.as_deref() != Some(id) {
            continue;
        }
        let rec = found.entry(id.to_string()).or_default();
        if rec.project.is_none() {
            rec.project = entry.project.filter(|p| !p.trim().is_empty());
        }
        if rec.first_prompt.is_none() {
            rec.first_prompt = entry.display.as_deref().and_then(prompt_text);
        }
        if rec.complete() {
            complete += 1;
            if complete == ids.len() {
                break;
            }
        }
    }
    found
}

/// The prompt as a one-line title: whitespace collapsed, cut to [`MAX_PROMPT`] chars.
/// `None` for an empty prompt or a slash command (`/clear`; a path such as
/// `/tmp/x explain` is a prompt).
fn prompt_text(display: &str) -> Option<String> {
    let text = display.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = text.split(' ').next().unwrap_or("");
    let command = first.len() > 1
        && first.starts_with('/')
        && first[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'));
    if text.is_empty() || command {
        return None;
    }
    Some(match text.char_indices().nth(MAX_PROMPT) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text,
    })
}

/// The value of the first `"sessionId"` key in a JSON line, if it is a session id.
/// Text inside JSON strings has its quotes escaped, so it cannot match the key.
fn session_id_of(line: &[u8]) -> Option<&str> {
    const KEY: &[u8] = br#""sessionId""#;
    let at = line.windows(KEY.len()).position(|w| w == KEY)?;
    let rest = line[at + KEY.len()..].trim_ascii_start();
    let rest = rest.strip_prefix(b":")?.trim_ascii_start();
    let rest = rest.strip_prefix(b"\"")?;
    let end = rest.iter().position(|&b| b == b'"')?;
    let id = std::str::from_utf8(&rest[..end]).ok()?;
    is_session_id(id).then_some(id)
}

/// Reads one line (without the newline) into `buf`, holding at most `cap` bytes of it.
/// `Some(true)`: a whole line; `Some(false)`: a longer line, whose rest was skipped;
/// `None`: end of input.
fn read_line_capped(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Option<bool>> {
    buf.clear();
    let mut read_any = false;
    let mut whole = true;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(read_any.then_some(whole));
        }
        read_any = true;
        let (len, end) = match chunk.iter().position(|&b| b == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        let room = cap.saturating_sub(buf.len());
        if len > room {
            whole = false;
        }
        buf.extend_from_slice(&chunk[..len.min(room)]);
        reader.consume(if end { len + 1 } else { len });
        if end {
            return Ok(Some(whole));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const B: &str = "aaaaaaaa-0000-4000-8000-000000000002";
    const C: &str = "aaaaaaaa-0000-4000-8000-000000000003";

    fn line(id: &str, display: &str, project: &str) -> String {
        serde_json::json!({
            "display": display,
            "pastedContents": {"1": {"content": "secret pasted text"}},
            "timestamp": 1,
            "project": project,
            "sessionId": id,
        })
        .to_string()
            + "\n"
    }

    fn ids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn first_prompt_and_project_of_each_session() {
        let text = [
            line(B, "unrelated", "/w/b"),
            line(A, "/clear", "/w/a"),
            line(A, "  fix   the\nlogin bug ", "/w/a"),
            line(A, "second prompt", "/w/a"),
        ]
        .concat();
        let found = recall_from(text.as_bytes(), &ids(&[A, C]));
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[A],
            Recalled {
                first_prompt: Some("fix the login bug".into()),
                project: Some("/w/a".into()),
            }
        );
        // Nothing of the pasted content is kept.
        assert!(!format!("{found:?}").contains("secret"));
    }

    #[test]
    fn bad_lines_and_missing_fields_are_skipped() {
        let text: Vec<u8> = [
            b"not json\n".to_vec(),
            b"\n".to_vec(),
            // The id appears, but the line is cut off.
            format!(r#"{{"sessionId":"{A}","display":"cut"#).into_bytes(),
            b"\n".to_vec(),
            format!(r#"{{"sessionId":"{A}","display":42}}"#).into_bytes(),
            b"\n".to_vec(),
            format!(r#"{{"sessionId":"{A}"}}"#).into_bytes(),
            b"\n".to_vec(),
            format!(r#"{{"sessionId" : "{A}", "project": "/w/a"}}"#).into_bytes(),
            b"\n".to_vec(),
            // Invalid UTF-8 inside the display.
            format!(r#"{{"sessionId":"{A}","display":""#).into_bytes(),
            vec![0xff, 0xfe],
            b"\"}\n".to_vec(),
            line(A, "the prompt", "/w/other").into_bytes(),
        ]
        .concat();
        let found = recall_from(text.as_slice(), &ids(&[A]));
        assert_eq!(found[A].first_prompt.as_deref(), Some("the prompt"));
        // The first project seen wins.
        assert_eq!(found[A].project.as_deref(), Some("/w/a"));
    }

    #[test]
    fn a_session_id_quoted_in_a_prompt_is_not_the_key() {
        let quoted = serde_json::json!({
            "display": format!(r#"what is "sessionId":"{A}""#),
            "sessionId": B,
        })
        .to_string();
        assert_eq!(session_id_of(quoted.as_bytes()), Some(B));
        let found = recall_from((quoted + "\n").as_bytes(), &ids(&[A]));
        assert!(found.is_empty());
    }

    #[test]
    fn slash_commands_are_not_prompts() {
        assert_eq!(prompt_text("/clear"), None);
        assert_eq!(prompt_text("/model opus"), None);
        assert_eq!(prompt_text("/plugin:cmd x"), None);
        assert_eq!(prompt_text("   "), None);
        assert_eq!(
            prompt_text("/tmp/a.log explain"),
            Some("/tmp/a.log explain".into())
        );
        assert_eq!(prompt_text("/"), Some("/".into()));
        let long = prompt_text(&"长".repeat(MAX_PROMPT + 5)).unwrap();
        assert_eq!(long.chars().count(), MAX_PROMPT + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn huge_lines_are_skipped_without_losing_the_next_ones() {
        let mut text = format!(r#"{{"sessionId":"{A}","display":"{}"}}"#, "x".repeat(300));
        text += "\n";
        text += r#"{"short":"line"}"#;
        text += "\n";
        let mut reader = std::io::BufReader::with_capacity(16, text.as_bytes());
        let mut buf = Vec::new();
        assert_eq!(
            read_line_capped(&mut reader, &mut buf, 100).unwrap(),
            Some(false)
        );
        assert_eq!(buf.len(), 100);
        assert_eq!(
            read_line_capped(&mut reader, &mut buf, 100).unwrap(),
            Some(true)
        );
        assert!(buf.starts_with(b"{") && !buf.ends_with(b"\n"));
        assert_eq!(read_line_capped(&mut reader, &mut buf, 100).unwrap(), None);
        // A last line without a newline is still a line.
        let mut reader = "a\nb".as_bytes();
        assert_eq!(
            read_line_capped(&mut reader, &mut buf, 10).unwrap(),
            Some(true)
        );
        assert_eq!(
            read_line_capped(&mut reader, &mut buf, 10).unwrap(),
            Some(true)
        );
        assert_eq!(buf, b"b");
        assert_eq!(read_line_capped(&mut reader, &mut buf, 10).unwrap(), None);
    }

    #[test]
    fn a_big_history_is_read_from_disk_and_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut text = String::new();
        for i in 0..20_000 {
            text += &line(&format!("bbbbbbbb-0000-4000-8000-{i:012}"), "other", "/w/x");
        }
        // One huge prompt (over the line cap) before the session's real first one.
        text += &format!(
            r#"{{"sessionId":"{A}","display":"{}"}}"#,
            "y".repeat(MAX_LINE)
        );
        text += "\n";
        text += &line(A, "found it", "/w/a");
        std::fs::write(&path, &text).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();

        let found = recall(dir.path(), &ids(&[A, B]));
        assert_eq!(found[A].first_prompt.as_deref(), Some("found it"));
        assert!(!found.contains_key(B));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        // No file, or nothing asked: nothing found.
        assert!(recall(&dir.path().join("missing"), &ids(&[A])).is_empty());
        assert!(recall(dir.path(), &HashSet::new()).is_empty());
    }

    /// Only the start of the history is read: a session first seen past the limit has
    /// no first prompt, and a line cut by the limit gives nothing.
    #[test]
    fn the_history_is_read_up_to_a_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let a = line(A, "early", "/w/a");
        let b = line(B, "cut off", "/w/b");
        let text = a.clone() + &line(C, "other", "/w/c") + &b + &line(B, "late", "/w/b");
        std::fs::write(&path, &text).unwrap();
        let start_of_b = (text.len() - b.len() - line(B, "late", "/w/b").len()) as u64;

        let found = recall_at(&path, &ids(&[A, B]), start_of_b + b.len() as u64 - 2);
        assert_eq!(found[A].first_prompt.as_deref(), Some("early"));
        assert!(!found.contains_key(B), "{found:?}");
        let found = recall_at(&path, &ids(&[A, B]), a.len() as u64);
        assert_eq!(found.len(), 1);
        // Cut before its closing brace (the newline alone does not matter).
        assert_eq!(recall_at(&path, &ids(&[A]), a.len() as u64 - 1).len(), 1);
        assert!(recall_at(&path, &ids(&[A]), a.len() as u64 - 2).is_empty());
        // With room for it all, the first prompt of B is the one cut off before.
        let found = recall_at(&path, &ids(&[A, B]), MAX_HISTORY);
        assert_eq!(found[B].first_prompt.as_deref(), Some("cut off"));
    }

    /// Reading stops once every session asked for has a first prompt and a project:
    /// what comes after is never read.
    #[test]
    fn reading_stops_when_everything_is_found() {
        struct Unreachable;
        impl Read for Unreachable {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("read past what was needed");
            }
        }
        let text = line(A, "/clear", "/w/a") + &line(B, "b", "/w/b") + &line(A, "a", "/w/a");
        let reader = BufReader::with_capacity(16, text.as_bytes().chain(Unreachable));
        let found = recall_from(reader, &ids(&[A, B]));
        assert_eq!(found[A].first_prompt.as_deref(), Some("a"));
        assert_eq!(found[B].first_prompt.as_deref(), Some("b"));
    }
}
