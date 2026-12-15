//! Resuming a session: run `claude --resume <id>` in the session's own directory.

use super::running::Registration;
use super::session::Session;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What to run to resume a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Directory to run in; `None` keeps the current one.
    pub dir: Option<PathBuf>,
    /// The recorded directory, when it no longer exists.
    pub missing_dir: Option<String>,
    pub args: Vec<String>,
}

/// `claude`, or `$CCK_CLAUDE` (used by tests and for wrappers).
pub fn claude_bin() -> OsString {
    std::env::var_os("CCK_CLAUDE")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "claude".into())
}

/// Plans the resume of `s`. `fallback_cwd` is the project's directory, for sessions
/// that never recorded one. With `fork`, Claude Code copies the history into a new
/// session id and leaves the original untouched.
pub fn plan(s: &Session, fallback_cwd: Option<&str>, fork: bool) -> Plan {
    let mut args = vec!["--resume".to_string(), s.id.clone()];
    if fork {
        args.push("--fork-session".into());
    }
    let recorded = s.cwd.as_deref().or(fallback_cwd);
    let (dir, missing_dir) = match recorded {
        Some(d) if PathBuf::from(d).is_dir() => (Some(PathBuf::from(d)), None),
        // Claude Code finds the session from any directory when its id is unique, so
        // resuming from here still works; the user is told where it ran before.
        Some(d) => (None, Some(d.to_string())),
        None => (None, None),
    };
    Plan {
        dir,
        missing_dir,
        args,
    }
}

impl Plan {
    /// The `claude` command this plan runs.
    pub fn launch(&self) -> Launch {
        Launch {
            dir: self.dir.clone(),
            argv: std::iter::once(claude_bin())
                .chain(self.args.iter().map(OsString::from))
                .collect(),
        }
    }

    /// The equivalent shell command, for copying.
    pub fn shell_command(&self) -> String {
        self.launch().shell_command()
    }

    /// Replaces this process with `claude`. Only returns on failure.
    pub fn exec(&self) -> io::Error {
        self.launch().exec()
    }
}

/// A command to run somewhere: here, or in a new tab or window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// Directory to run in; `None` keeps the current one.
    pub dir: Option<PathBuf>,
    /// The program, then its arguments.
    pub argv: Vec<OsString>,
}

impl Launch {
    /// The equivalent shell command (`cd <dir> && <program> <args>`), quoted.
    pub fn shell_command(&self) -> String {
        let run = self
            .argv
            .iter()
            .map(|a| shell_quote(&a.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        match &self.dir {
            Some(d) => format!("cd {} && {run}", shell_quote(&d.to_string_lossy())),
            None => run,
        }
    }

    /// Replaces this process with the command. Only returns on failure.
    pub fn exec(&self) -> io::Error {
        let Some((program, args)) = self.argv.split_first() else {
            return io::Error::new(io::ErrorKind::InvalidInput, "nothing to run");
        };
        let mut cmd = Command::new(program);
        cmd.args(args);
        if let Some(d) = &self.dir {
            cmd.current_dir(d).env("PWD", d);
        }
        exec(cmd)
    }
}

/// Where a session is when the user asks to go to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Not running: resume it.
    Idle,
    /// A background session (`claude --bg`): `claude attach <job>` reaches it.
    Background { job: String },
    /// An interactive process, on terminal `tty` (`None` if it has none we can see).
    /// Resuming it again would have two processes writing one transcript.
    Running { pid: i64, tty: Option<String> },
}

/// Finds where session `id` runs among the live `regs`. `tty_of` looks up a pid's
/// terminal (a parameter so tests need no processes).
pub fn place(id: &str, regs: &[Registration], tty_of: impl Fn(i64) -> Option<String>) -> Place {
    let mine: Vec<&Registration> = regs.iter().filter(|r| r.session_id == id).collect();
    if let Some(job) = mine.iter().find_map(|r| r.job_id.clone()) {
        return Place::Background { job };
    }
    match mine.first() {
        Some(r) => Place::Running {
            pid: r.pid,
            tty: tty_of(r.pid),
        },
        None => Place::Idle,
    }
}

/// `claude attach <job>`.
pub fn attach_launch(job: &str) -> Launch {
    Launch {
        dir: None,
        argv: vec![claude_bin(), "attach".into(), job.into()],
    }
}

/// `claude attach <job>`, for running in a shell.
pub fn attach_command(job: &str) -> String {
    attach_launch(job).shell_command()
}

/// Replaces this process with `claude attach <job>`. Only returns on failure.
pub fn exec_attach(job: &str) -> io::Error {
    attach_launch(job).exec()
}

/// The file the shell function of `cck init` gives cck: written with the directory
/// of a session resumed in this terminal, it `cd`s there once `claude` exits.
pub const CD_FILE_VAR: &str = "CCK_CD_FILE";

/// Tells the shell function of `cck init`, if cck runs under it, to go to `dir` once
/// `claude` exits. Silent when it cannot: resuming must not depend on it.
pub fn tell_shell(dir: &Path) {
    if let Some(file) = std::env::var_os(CD_FILE_VAR).filter(|f| !f.is_empty()) {
        let _ = write_cd_file(Path::new(&file), dir);
    }
}

/// Writes `dir` into `file` for the shell function to read, and says whether it did.
/// The function made `file` (mktemp): only an existing regular file is written, never
/// created, and a link or a FIFO in its place is left alone. Only an absolute path to
/// a directory without a newline is written, as the function reads one line and must
/// not take it for an option to `cd`.
#[cfg(unix)]
fn write_cd_file(file: &Path, dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = dir.as_os_str().as_bytes();
    if !dir.is_absolute() || bytes.contains(&b'\n') || !dir.is_dir() {
        return false;
    }
    // No O_CREAT; O_NONBLOCK so a FIFO cannot hold up the resume.
    let Ok(mut f) = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
    else {
        return false;
    };
    // Truncate only once it is known to be a regular file.
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    f.set_len(0).is_ok() && f.write_all(bytes).is_ok()
}

#[cfg(not(unix))]
fn write_cd_file(_file: &Path, _dir: &Path) -> bool {
    false
}

/// Replaces this process with `cmd`. Only returns on failure. `claude` and what it
/// runs do not get `CCK_CD_FILE`: a cck started from there must not write the file.
#[cfg(unix)]
pub fn exec(mut cmd: Command) -> io::Error {
    use std::os::unix::process::CommandExt;
    cmd.env_remove(CD_FILE_VAR).exec()
}

#[cfg(not(unix))]
pub fn exec(mut cmd: Command) -> io::Error {
    cmd.env_remove(CD_FILE_VAR);
    match cmd.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => e,
    }
}

/// Quotes `s` for POSIX shells when needed.
pub fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Copies `text` with the first clipboard tool found. False when none works.
pub fn copy_to_clipboard(text: &str) -> bool {
    const TOOLS: &[&[&str]] = &[
        &["pbcopy"],
        &["wl-copy"],
        &["xclip", "-selection", "clipboard"],
        &["xsel", "--clipboard", "--input"],
    ];
    TOOLS.iter().any(|tool| {
        let Ok(mut child) = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let wrote = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
        child.wait().is_ok_and(|s| s.success()) && wrote
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn session(cwd: Option<&str>) -> Session {
        Session {
            id: "0123abcd-0000-4000-8000-00000000beef".into(),
            path: PathBuf::new(),
            project_dir: "-w".into(),
            modified: SystemTime::UNIX_EPOCH,
            size: 0,
            extra: 0,
            title: String::new(),
            cwd: cwd.map(Into::into),
            branch: None,
        }
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/Users/me/app"), "/Users/me/app");
        assert_eq!(shell_quote("/Users/me/my app"), "'/Users/me/my app'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("/Users/me/个人资料"), "'/Users/me/个人资料'");
        assert_eq!(shell_quote(""), "''");
    }

    fn reg(pid: i64, id: &str, job: Option<&str>) -> Registration {
        Registration {
            pid,
            session_id: id.into(),
            name: None,
            job_id: job.map(Into::into),
        }
    }

    #[test]
    fn places_running_sessions() {
        let tty = |pid: i64| (pid == 7).then(|| "/dev/ttys007".to_string());
        let regs = [
            reg(7, "a", None),
            reg(8, "b", None),
            reg(9, "c", None),
            reg(10, "c", Some("job-c")),
        ];
        assert_eq!(
            place("a", &regs, tty),
            Place::Running {
                pid: 7,
                tty: Some("/dev/ttys007".into())
            }
        );
        assert_eq!(place("b", &regs, tty), Place::Running { pid: 8, tty: None });
        // A background session wins over an interactive process on the same id.
        assert_eq!(
            place("c", &regs, tty),
            Place::Background {
                job: "job-c".into()
            }
        );
        assert_eq!(place("d", &regs, tty), Place::Idle);
    }

    #[test]
    fn plans_existing_and_missing_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().to_string_lossy().into_owned();

        let p = plan(&session(Some(&here)), None, false);
        assert_eq!(p.dir.as_deref(), Some(dir.path()));
        assert_eq!(p.missing_dir, None);
        assert_eq!(p.args, ["--resume", "0123abcd-0000-4000-8000-00000000beef"]);

        let p = plan(&session(None), Some(&here), true);
        assert_eq!(p.dir.as_deref(), Some(dir.path()));
        assert_eq!(p.args.last().map(String::as_str), Some("--fork-session"));

        let p = plan(&session(Some("/no/such/dir/cck")), None, false);
        assert_eq!(p.dir, None);
        assert_eq!(p.missing_dir.as_deref(), Some("/no/such/dir/cck"));
    }

    #[test]
    fn launches_print_as_shell_commands() {
        let l = Launch {
            dir: Some("/Users/me/my app".into()),
            argv: ["claude", "--resume", "0123abcd"]
                .map(OsString::from)
                .into(),
        };
        assert_eq!(
            l.shell_command(),
            "cd '/Users/me/my app' && claude --resume 0123abcd"
        );
        let l = Launch {
            dir: None,
            argv: [
                "tmux",
                "-S",
                "/tmp/tmux-501/default",
                "attach-session",
                "-t",
                "$1",
            ]
            .map(OsString::from)
            .into(),
        };
        assert_eq!(
            l.shell_command(),
            "tmux -S /tmp/tmux-501/default attach-session -t '$1'"
        );
        let err = Launch {
            dir: None,
            argv: vec![],
        }
        .exec();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    mod cd_file {
        use super::super::write_cd_file;
        use std::fs;

        #[test]
        fn writes_the_directory_into_an_existing_file() {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("my app");
            fs::create_dir(&dir).unwrap();
            let file = t.path().join("cd");
            fs::write(&file, "old contents, longer than the path").unwrap();
            assert!(write_cd_file(&file, &dir));
            assert_eq!(fs::read(&file).unwrap(), dir.as_os_str().as_encoded_bytes());
        }

        #[test]
        fn never_creates_the_file() {
            let t = tempfile::tempdir().unwrap();
            let file = t.path().join("cd");
            assert!(!write_cd_file(&file, t.path()));
            assert!(!file.exists());
        }

        #[test]
        fn skips_a_directory_with_a_newline() {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("a\nb");
            fs::create_dir(&dir).unwrap();
            let file = t.path().join("cd");
            fs::write(&file, "").unwrap();
            assert!(!write_cd_file(&file, &dir));
            assert_eq!(fs::read(&file).unwrap(), b"");
        }

        #[test]
        fn skips_a_directory_that_is_gone_or_relative() {
            let t = tempfile::tempdir().unwrap();
            let file = t.path().join("cd");
            fs::write(&file, "").unwrap();
            assert!(!write_cd_file(&file, &t.path().join("gone")));
            assert!(!write_cd_file(&file, std::path::Path::new("relative")));
            assert_eq!(fs::read(&file).unwrap(), b"");
        }

        #[test]
        fn leaves_links_fifos_and_directories_alone() {
            let t = tempfile::tempdir().unwrap();
            let target = t.path().join("target");
            fs::write(&target, "keep").unwrap();
            let link = t.path().join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(!write_cd_file(&link, t.path()));
            assert_eq!(fs::read(&target).unwrap(), b"keep");

            let fifo = t.path().join("fifo");
            let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a valid C string for a path in a fresh temporary directory.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            // Returns at once, with no reader: O_NONBLOCK.
            assert!(!write_cd_file(&fifo, t.path()));

            assert!(!write_cd_file(t.path(), t.path()));
        }
    }
}
