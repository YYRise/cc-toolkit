//! Renaming a session the way Claude Code's `/rename` does: one line appended to its
//! transcript, `{"type":"custom-title","customTitle":"...","sessionId":"..."}`. The
//! last such line wins when the transcript is read, so nothing already written is
//! touched.
//!
//! A running session is refused: Claude Code keeps its title in memory and appends it
//! again from time to time, which would put the old title back over ours.

use super::delete::check_session;
use super::running::running_session_ids;
use super::session::Session;
use super::typein::resume_line;
use crate::i18n::lang;
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The longest title kept, in characters.
pub const MAX_TITLE_CHARS: usize = 200;

/// `name` on one line (every run of whitespace, tabs and newlines included, becomes
/// one space), trimmed and cut to [`MAX_TITLE_CHARS`] characters. `None` if nothing
/// is left.
pub fn sanitize(name: &str) -> Option<String> {
    let one_line = name.split_whitespace().collect::<Vec<_>>().join(" ");
    // Cutting can leave a space at the end; chars, not bytes, so no character is split.
    let cut: String = one_line.chars().take(MAX_TITLE_CHARS).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// The line `/rename` writes. Field order is part of the format: the reader looks for
/// the line by its first bytes.
#[derive(Serialize)]
struct TitleLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "customTitle")]
    custom_title: &'a str,
    #[serde(rename = "sessionId")]
    session_id: &'a str,
}

/// The bytes to append for `title`: the line and its newline, behind another newline
/// when the file `ends_with_newline` is false (a line cut short by a crash or by a
/// write in progress), so the new line never joins it.
fn line_bytes(id: &str, title: &str, ends_with_newline: bool) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    if !ends_with_newline {
        buf.push(b'\n');
    }
    serde_json::to_writer(
        &mut buf,
        &TitleLine {
            kind: "custom-title",
            custom_title: title,
            session_id: id,
        },
    )?;
    buf.push(b'\n');
    Ok(buf)
}

/// Appends the title line to the transcript at `path`, in one write. The file must
/// exist; nothing in it is rewritten.
pub fn append_title(path: &Path, id: &str, title: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let len = file.metadata()?.len();
    let ends_with_newline = if len == 0 {
        true
    } else {
        let mut last = [0u8; 1];
        file.seek(SeekFrom::Start(len - 1))?;
        file.read_exact(&mut last)?;
        last[0] == b'\n'
    };
    let buf = line_bytes(id, title, ends_with_newline)?;
    // Append mode writes at the end whatever the position above.
    file.write_all(&buf)
        .with_context(|| format!("write {}", path.display()))
}

/// Gives `session` the title `name` (cleaned up by [`sanitize`]) and returns the title
/// as written. Refuses a bad id, an empty name and a running session.
pub fn rename(config_dir: &Path, session: &Session, name: &str) -> Result<String> {
    let l = lang();
    if resume_line(&session.id).is_none() {
        bail!("{}", l.rename_bad_id(&session.id));
    }
    check_session(config_dir, session)?;
    let Some(title) = sanitize(name) else {
        bail!("{}", l.rename_empty());
    };
    if running_session_ids(config_dir).contains(&session.id) {
        bail!("{}", l.rename_running());
    }
    append_title(&session.path, &session.id, &title)?;
    Ok(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::parse::summarize;
    use std::fs;
    use std::io::BufReader;
    use std::time::SystemTime;

    const ID: &str = "0123abcd-0000-4000-8000-00000000beef";

    fn title_of(path: &Path) -> Option<String> {
        let f = fs::File::open(path).unwrap();
        summarize(BufReader::new(f)).unwrap().custom_title
    }

    fn session_in(config: &Path, id: &str, body: &str) -> Session {
        let dir = config.join("projects").join("-tmp-app");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, body).unwrap();
        Session {
            id: id.into(),
            path,
            project_dir: "-tmp-app".into(),
            modified: SystemTime::UNIX_EPOCH,
            size: body.len() as u64,
            extra: 0,
            title: String::new(),
            cwd: None,
            branch: None,
        }
    }

    const BODY: &str = "{\"type\":\"ai-title\",\"aiTitle\":\"old\"}\n\
                        {\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";

    #[test]
    fn sanitizing_makes_one_trimmed_line_of_at_most_200_chars() {
        assert_eq!(sanitize("  a \t b\n\nc  ").as_deref(), Some("a b c"));
        assert_eq!(sanitize(" \t\n "), None);
        assert_eq!(sanitize(""), None);
        // Characters, not bytes: 200 Chinese characters are 600 bytes and all stay.
        let zh = "改".repeat(250);
        assert_eq!(sanitize(&zh).unwrap().chars().count(), 200);
        assert_eq!(sanitize(&"x".repeat(199)).unwrap().len(), 199);
        // A cut that ends on a space leaves no trailing space.
        let s = format!("{} tail", "x".repeat(199));
        assert_eq!(sanitize(&s).unwrap(), "x".repeat(199));
    }

    #[test]
    fn the_line_has_the_shape_of_slash_rename() {
        let b = line_bytes(ID, "a \"q\" 改名", true).unwrap();
        assert_eq!(
            String::from_utf8(b).unwrap(),
            format!(
                "{{\"type\":\"custom-title\",\"customTitle\":\"a \\\"q\\\" 改名\",\"sessionId\":\"{ID}\"}}\n"
            )
        );
    }

    #[test]
    fn appending_adds_one_line_and_leaves_the_rest_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID, BODY);
        assert_eq!(title_of(&s.path), None);
        append_title(&s.path, ID, "new name").unwrap();
        let text = fs::read_to_string(&s.path).unwrap();
        assert!(text.starts_with(BODY));
        let added = &text[BODY.len()..];
        assert_eq!(added.matches('\n').count(), 1);
        assert!(added.ends_with('\n'));
        for line in text.lines() {
            serde_json::from_str::<serde_json::Value>(line).unwrap();
        }
        assert_eq!(title_of(&s.path).as_deref(), Some("new name"));
        // The last one wins.
        append_title(&s.path, ID, "newer").unwrap();
        assert_eq!(title_of(&s.path).as_deref(), Some("newer"));
    }

    #[test]
    fn a_missing_final_newline_does_not_glue_the_line_on() {
        let dir = tempfile::tempdir().unwrap();
        let cut = "{\"type\":\"user\",\"mess";
        let body = format!("{BODY}{cut}");
        let s = session_in(dir.path(), ID, &body);
        append_title(&s.path, ID, "fresh").unwrap();
        let text = fs::read_to_string(&s.path).unwrap();
        assert!(text.starts_with(&body));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[lines.len() - 2], cut);
        assert_eq!(title_of(&s.path).as_deref(), Some("fresh"));
    }

    #[test]
    fn an_empty_file_gets_just_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID, "");
        append_title(&s.path, ID, "t").unwrap();
        let text = fs::read_to_string(&s.path).unwrap();
        assert!(text.starts_with("{\"type\":\"custom-title\""));
        assert_eq!(title_of(&s.path).as_deref(), Some("t"));
    }

    #[test]
    fn rename_cleans_the_name_and_returns_it() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID, BODY);
        let t = rename(dir.path(), &s, "  two\twords\n").unwrap();
        assert_eq!(t, "two words");
        assert_eq!(title_of(&s.path).as_deref(), Some("two words"));
    }

    #[test]
    fn an_empty_name_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID, BODY);
        assert!(rename(dir.path(), &s, " \t ").is_err());
        assert_eq!(fs::read_to_string(&s.path).unwrap(), BODY);
    }

    #[test]
    fn a_bad_id_is_refused_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        for id in [
            "../x",
            "short",
            "0123abcd/0000",
            "zzzzzzzz-0000-4000-8000-00000000beef",
        ] {
            let mut s = session_in(dir.path(), ID, BODY);
            s.id = id.into();
            assert!(rename(dir.path(), &s, "x").is_err(), "{id}");
        }
        let path = dir
            .path()
            .join("projects/-tmp-app")
            .join(format!("{ID}.jsonl"));
        assert_eq!(fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn a_running_session_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID, BODY);
        let sessions = dir.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        // This test process is alive, so the registration counts.
        fs::write(
            sessions.join("1.json"),
            format!("{{\"pid\":{},\"sessionId\":\"{ID}\"}}", std::process::id()),
        )
        .unwrap();
        let err = rename(dir.path(), &s, "x").unwrap_err();
        assert!(format!("{err}").contains("/rename"), "{err}");
        assert_eq!(fs::read_to_string(&s.path).unwrap(), BODY);
        // A registration of a dead process does not block.
        fs::write(
            sessions.join("1.json"),
            format!("{{\"pid\":{},\"sessionId\":\"{ID}\"}}", i32::MAX),
        )
        .unwrap();
        assert!(rename(dir.path(), &s, "x").is_ok());
    }
}
