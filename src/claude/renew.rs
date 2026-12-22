//! Restarting a session's cleanup clock. Claude Code deletes a transcript whose last
//! modification is older than `cleanupPeriodDays`, and cck's countdown is counted from
//! the same time: the modified time of the `<id>.jsonl` file. Renewing sets exactly that
//! to now and nothing else; the transcript is opened read-only, so no byte can change.
//!
//! A running session is renewed like any other: Claude Code appends to its transcript
//! all the time, which moves the modified time the same way, so this is harmless.

use super::delete::check_session;
use super::session::Session;
use super::typein::resume_line;
use crate::i18n::lang;
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::path::Path;
use std::time::SystemTime;

/// Sets the modified time of `session`'s transcript to now. Refuses a bad id or a path
/// outside `config_dir`'s projects. Content, size and access time are left alone.
pub fn renew(config_dir: &Path, session: &Session) -> Result<()> {
    if resume_line(&session.id).is_none() {
        bail!("{}", lang().rename_bad_id(&session.id));
    }
    check_session(config_dir, session)?;
    // Read-only is enough: setting the times needs ownership, not write access.
    let file =
        File::open(&session.path).with_context(|| format!("open {}", session.path.display()))?;
    file.set_modified(SystemTime::now())
        .with_context(|| format!("set modified time of {}", session.path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    const ID: &str = "0123abcd-0000-4000-8000-00000000beef";
    const BODY: &str = "{\"type\":\"ai-title\",\"aiTitle\":\"old\"}\n{\"type\":\"user\"}";

    /// A transcript in a temporary config dir, last modified 40 days ago.
    fn session_in(config: &Path, id: &str) -> Session {
        let dir = config.join("projects").join("-tmp-app");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, BODY).unwrap();
        let old = SystemTime::now() - Duration::from_secs(40 * 86_400);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        Session {
            id: id.into(),
            path,
            project_dir: "-tmp-app".into(),
            modified: old,
            size: BODY.len() as u64,
            extra: 0,
            title: String::new(),
            cwd: None,
            branch: None,
        }
    }

    #[test]
    fn sets_the_modified_time_to_now_and_leaves_the_bytes_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID);
        renew(dir.path(), &s).unwrap();
        let meta = fs::metadata(&s.path).unwrap();
        let age = SystemTime::now()
            .duration_since(meta.modified().unwrap())
            .unwrap_or_default();
        assert!(age < Duration::from_secs(60), "{age:?}");
        assert_eq!(fs::read_to_string(&s.path).unwrap(), BODY);
        assert_eq!(meta.len(), BODY.len() as u64);
    }

    #[test]
    fn works_on_a_read_only_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID);
        let mut perms = fs::metadata(&s.path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&s.path, perms).unwrap();
        renew(dir.path(), &s).unwrap();
        let age = SystemTime::now()
            .duration_since(fs::metadata(&s.path).unwrap().modified().unwrap())
            .unwrap_or_default();
        assert!(age < Duration::from_secs(60));
    }

    #[test]
    fn refuses_a_bad_id_and_a_path_outside_the_projects() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session_in(dir.path(), ID);
        let before = fs::metadata(&s.path).unwrap().modified().unwrap();
        s.id = "../x".into();
        assert!(renew(dir.path(), &s).is_err());
        // A valid id whose file is somewhere else.
        let other = tempfile::tempdir().unwrap();
        let elsewhere = session_in(other.path(), ID);
        assert!(renew(dir.path(), &elsewhere).is_err());
        let after = fs::metadata(&elsewhere.path).unwrap().modified().unwrap();
        assert!(SystemTime::now().duration_since(after).unwrap() > Duration::from_secs(86_400));
        assert_eq!(fs::metadata(&s.path).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_missing_transcript_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let s = session_in(dir.path(), ID);
        fs::remove_file(&s.path).unwrap();
        assert!(renew(dir.path(), &s).is_err());
    }
}
