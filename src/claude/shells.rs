//! Shell commands Claude Code is running for its sessions: what the Bash tool started,
//! mostly `run_in_background` ones such as dev servers and watchers.
//!
//! Claude Code runs each command as
//! `<shell> -c 'source <config>/shell-snapshots/snapshot-… && … && eval '<command>' …
//! && pwd -P >| /tmp/claude-…-cwd'`, with stdout and stderr going to
//! `<tmp>/claude-<uid>/<project>/<id>/tasks/<task-id>.output`.
//! There is no registry, so commands are found in the process table by that wrapper.
//! The owner is the parent process, looked up in Claude Code's registrations (the id
//! in the output path is not reliable: a continued conversation keeps writing to the
//! directory of an earlier one). A command whose parent is not a registered Claude Code
//! process is an orphan: its session exited and left it running.
//!
//! Stopping one signals its whole process group (the wrapper leads it, so this takes
//! the command's children too), and only after checking again that the pid still
//! belongs to the same wrapper process: pids get reused.

use super::procs::{self, Proc};
use super::running::Registration;
use chrono::{DateTime, Local};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SNAPSHOT_MARK: &str = "/shell-snapshots/snapshot-";

#[derive(Debug, Clone)]
pub struct Shell {
    pub pid: i32,
    pub pgid: i32,
    /// `ps` start time, to recognise the process again before signalling it.
    pub start: String,
    pub started: Option<DateTime<Local>>,
    /// The command as Claude Code wrote it, without the wrapper.
    pub command: String,
    pub owner: Owner,
    /// The `.output` file, when it could be read from the process.
    pub output: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// A live Claude Code process: its current session and the name `claude agents`
    /// shows.
    Session {
        pid: i32,
        session_id: String,
        name: Option<String>,
    },
    /// The parent is not a Claude Code process (usually pid 1): the session exited.
    Orphan,
}

/// Running Claude Code shell commands, oldest first. `exclude_ancestors_of` (this
/// process) keeps the command that runs cck itself out of the list.
pub fn find(live: &[Registration], exclude_ancestors_of: i32) -> io::Result<Vec<Shell>> {
    let procs = procs::list()?;
    Ok(collect(&procs, live, exclude_ancestors_of, procs::files))
}

fn collect(
    procs: &[Proc],
    live: &[Registration],
    me: i32,
    files: impl Fn(&[i32]) -> HashMap<i32, procs::Files>,
) -> Vec<Shell> {
    let by_pid: HashMap<i32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut ancestors = HashSet::new();
    let mut cur = me;
    while let Some(p) = by_pid.get(&cur) {
        if !ancestors.insert(cur) || p.ppid == cur {
            break;
        }
        cur = p.ppid;
    }
    let wrappers: Vec<&Proc> = procs
        .iter()
        .filter(|p| is_wrapper(&p.command) && !ancestors.contains(&p.pid))
        // The outermost wrapper only: a command may itself start a shell via Claude's.
        .filter(|p| by_pid.get(&p.ppid).is_none_or(|q| !is_wrapper(&q.command)))
        .collect();
    let fds = files(&wrappers.iter().map(|p| p.pid).collect::<Vec<_>>());
    let owners: HashMap<i64, &Registration> = live.iter().map(|r| (r.pid, r)).collect();
    let mut shells: Vec<Shell> = wrappers
        .into_iter()
        .map(|p| {
            let f = fds.get(&p.pid).cloned().unwrap_or_default();
            Shell {
                pid: p.pid,
                pgid: p.pgid,
                start: p.start.clone(),
                started: p.started(),
                command: user_command(&p.command),
                owner: match owners.get(&(p.ppid as i64)) {
                    Some(r) => Owner::Session {
                        pid: p.ppid,
                        session_id: r.session_id.clone(),
                        name: r.name.clone(),
                    },
                    None => Owner::Orphan,
                },
                output: f.stdout.filter(|p| is_task_output(p)),
                cwd: f.cwd,
            }
        })
        .collect();
    shells.sort_by_key(|s| s.started);
    shells
}

/// `<shell> -c 'source …/shell-snapshots/snapshot-…'`
fn is_wrapper(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let shell = words.next().unwrap_or_default();
    let is_shell = ["sh", "bash", "zsh"]
        .iter()
        .any(|s| shell == *s || shell.ends_with(&format!("/{s}")));
    is_shell && words.next() == Some("-c") && command.contains(SNAPSHOT_MARK)
}

/// The command inside `eval '…'`, unquoted; the whole line when the shape is unknown.
fn user_command(wrapper: &str) -> String {
    let inner = wrapper.find("eval '").and_then(|start| {
        let body = &wrapper[start + "eval '".len()..];
        let end = body.rfind(" && pwd -P").unwrap_or(body.len());
        let body = body[..end].trim_end();
        let body = body.strip_suffix("< /dev/null").unwrap_or(body).trim_end();
        body.strip_suffix('\'')
    });
    match inner {
        Some(s) => s.replace(r"'\''", "'"),
        None => wrapper.to_string(),
    }
}

/// `…/<project>/<session-id>/tasks/<task>.output`: a file worth tailing, not a pipe
/// or a terminal.
fn is_task_output(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "output")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "tasks")
}

/// What happened to a command we asked to stop.
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Exited after SIGTERM.
    Terminated,
    /// Still running after the grace period, so SIGKILL was sent.
    Killed,
    /// Already gone, or the pid now belongs to another process: nothing was sent.
    Gone,
}

/// Stops `shell` and its children: SIGTERM to its process group, then SIGKILL if it
/// is still there after `grace`.
pub fn stop(shell: &Shell, grace: Duration) -> io::Result<Stopped> {
    let same = |procs: &[Proc]| {
        procs
            .iter()
            .any(|p| p.pid == shell.pid && p.start == shell.start && is_wrapper(&p.command))
    };
    if !same(&procs::list()?) {
        return Ok(Stopped::Gone);
    }
    // Claude Code makes each command a group leader. If that ever changes, the group
    // would be someone else's: then only the wrapper is signalled.
    let group = shell.pgid == shell.pid;
    let send = |sig| {
        if group {
            procs::signal_group(shell.pgid, sig)
        } else {
            signal_one(shell.pid, sig)
        }
    };
    send(libc::SIGTERM)?;
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if !same(&procs::list()?) {
            return Ok(Stopped::Terminated);
        }
    }
    match send(libc::SIGKILL) {
        Ok(()) => Ok(Stopped::Killed),
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(Stopped::Terminated),
        Err(e) => Err(e),
    }
}

fn signal_one(pid: i32, sig: libc::c_int) -> io::Result<()> {
    if pid <= 1 {
        return Err(io::Error::other(format!("refusing pid {pid}")));
    }
    // SAFETY: kill() has no memory-safety preconditions.
    if unsafe { libc::kill(pid, sig) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const SID: &str = "cdb0bf1f-7443-4fb1-a129-29c389840b0f";

    fn wrapper(cmd: &str) -> String {
        format!(
            "/bin/zsh -c source /Users/me/.claude/shell-snapshots/snapshot-zsh-1-a.sh \
             2>/dev/null || true && \\builtin setopt NO_EXTENDED_GLOB 2>/dev/null || true \
             && eval '{}' < /dev/null && pwd -P >| /tmp/claude-e197-cwd",
            cmd.replace('\'', r"'\''")
        )
    }

    fn proc(pid: i32, ppid: i32, command: &str) -> Proc {
        Proc {
            pid,
            ppid,
            pgid: pid,
            start: "Mon Dec 7 13:38:01 2026".into(),
            command: command.into(),
        }
    }

    #[test]
    fn unwraps_the_command() {
        assert_eq!(user_command(&wrapper("npm run dev")), "npm run dev");
        assert_eq!(
            user_command(&wrapper("echo 'a b' && ls")),
            "echo 'a b' && ls"
        );
        assert_eq!(user_command("/bin/zsh -c foo"), "/bin/zsh -c foo");
    }

    #[test]
    fn recognises_wrappers_only() {
        assert!(is_wrapper(&wrapper("x")));
        assert!(is_wrapper(&wrapper("x").replacen("/bin/zsh", "bash", 1)));
        assert!(!is_wrapper("vim /x/shell-snapshots/snapshot-zsh-1.sh"));
        assert!(!is_wrapper("/bin/zsh -l"));
    }

    #[test]
    fn recognises_task_output_files() {
        let p = PathBuf::from(format!(
            "/tmp/claude-501/-Users-me-app/{SID}/tasks/b1.output"
        ));
        assert!(is_task_output(&p));
        assert!(!is_task_output(Path::new("/dev/ttys001")));
        assert!(!is_task_output(Path::new("/tmp/x/tasks/a.log")));
    }

    #[test]
    fn finds_owned_and_orphaned_commands_but_not_our_own() {
        let procs = vec![
            proc(100, 1, "claude"),
            proc(200, 100, &wrapper("npm run dev")),
            proc(201, 200, "node server.js"),
            proc(300, 1, &wrapper("python -m http.server")),
            // The command that runs cck itself, and a wrapper nested in a command.
            proc(400, 100, &wrapper("cck t")),
            proc(401, 400, "cck t"),
            proc(500, 200, &wrapper("inner")),
        ];
        let live = vec![Registration {
            pid: 100,
            session_id: SID.into(),
            name: Some("app-1f".into()),
            job_id: None,
        }];
        let files = |pids: &[i32]| {
            pids.iter()
                .map(|&pid| {
                    let out = format!("/tmp/claude-501/-Users-me-app/{SID}/tasks/t{pid}.output");
                    let f = procs::Files {
                        stdout: Some(PathBuf::from(out)),
                        cwd: Some(PathBuf::from("/app")),
                    };
                    (pid, f)
                })
                .collect()
        };
        let shells = collect(&procs, &live, 401, files);
        let got: Vec<(i32, &str, &Owner)> = shells
            .iter()
            .map(|s| (s.pid, s.command.as_str(), &s.owner))
            .collect();
        let owned = Owner::Session {
            pid: 100,
            session_id: SID.into(),
            name: Some("app-1f".into()),
        };
        assert_eq!(
            got,
            vec![
                (200, "npm run dev", &owned),
                (300, "python -m http.server", &Owner::Orphan)
            ]
        );
        assert!(shells[0].output.is_some());
    }

    #[test]
    fn stop_checks_identity_then_ends_the_group() {
        // A real wrapper-shaped process group: bash (leader) running sleep. Not
        // /bin/sh: in POSIX mode a failing `source` exits the shell. `; true` keeps bash
        // from replacing itself with `sleep`.
        let snapshot = "/nonexistent/shell-snapshots/snapshot-bash-test.sh";
        let mut child = {
            use std::os::unix::process::CommandExt;
            Command::new("/bin/bash")
                .args([
                    "-c",
                    &format!("source {snapshot} 2>/dev/null || true && eval 'sleep 30; true'"),
                ])
                .process_group(0)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let pid = child.id() as i32;
        std::thread::sleep(Duration::from_millis(200));
        let me = procs::list()
            .unwrap()
            .into_iter()
            .find(|p| p.pid == pid)
            .unwrap();
        let shell = Shell {
            pid,
            pgid: me.pgid,
            start: me.start.clone(),
            started: me.started(),
            command: "sleep 30".into(),
            owner: Owner::Orphan,
            output: None,
            cwd: None,
        };
        // A different start time means the pid is someone else's now: hands off.
        let imposter = Shell {
            start: "Thu Jan 1 00:00:00 1970".into(),
            ..shell.clone()
        };
        assert_eq!(stop(&imposter, Duration::ZERO).unwrap(), Stopped::Gone);
        assert!(child.try_wait().unwrap().is_none());

        assert_eq!(
            stop(&shell, Duration::from_secs(3)).unwrap(),
            Stopped::Terminated
        );
        child.wait().unwrap();
        assert_eq!(stop(&shell, Duration::ZERO).unwrap(), Stopped::Gone);
    }
}
