//! Resuming a session: run `claude --resume <id>` in the session's own directory.

use super::running::Registration;
use super::session::Session;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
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

/// Replaces this process with `cmd`. Only returns on failure.
#[cfg(unix)]
pub fn exec(mut cmd: Command) -> io::Error {
    use std::os::unix::process::CommandExt;
    cmd.exec()
}

#[cfg(not(unix))]
pub fn exec(mut cmd: Command) -> io::Error {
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
}
