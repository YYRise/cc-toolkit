//! Reaching sessions that run inside tmux: find the pane a terminal device belongs
//! to, show it in a client, attach to it, or open a window next to cck.
//!
//! Every value reaches tmux as an argument of its own, never through a shell, and the
//! ids tmux prints are checked before they are handed back to it.

use super::terminal;
use anyhow::{Result, bail};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// A pane, as `list-panes -a` prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    /// The terminal device its programs run on (`/dev/ttys012`, `/dev/pts/3`).
    pub tty: String,
    /// `%3`
    pub id: String,
    /// `@2`
    pub window: String,
    /// `$1`
    pub session: String,
    /// The window's number and the session's name, for messages.
    pub window_index: String,
    pub session_name: String,
}

/// A client: a terminal showing one of the server's sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// What `-c` takes: its terminal device, or `client-<pid>` when it has none.
    pub name: String,
    /// The terminal device it draws on; empty for a control-mode client without one.
    pub tty: String,
    pub pid: i64,
    /// The session it shows (`$1`).
    pub session: String,
    /// Its last activity (a key press, say), in seconds since the epoch.
    pub activity: u64,
    /// A control-mode client (iTerm2's `tmux -CC`) draws no screen of its own.
    pub control: bool,
}

/// What one tmux server reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub socket: PathBuf,
    pub panes: Vec<Pane>,
    pub clients: Vec<Client>,
}

impl Server {
    pub fn pane(&self, id: &str) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    /// The pane whose terminal device is `tty`: each device belongs to one pane.
    pub fn pane_on(&self, tty: &str) -> Option<&Pane> {
        self.panes.iter().find(|p| p.tty == tty)
    }

    /// Of the clients showing `session`, the one used last.
    pub fn latest_client(&self, session: &str) -> Option<&Client> {
        self.clients
            .iter()
            .filter(|c| c.session == session)
            .max_by_key(|c| c.activity)
    }
}

/// Panes and clients in one call; the first field tells the lines apart. Names come
/// last, so a tab inside one cannot shift the other fields.
const LIST: &[&str] = &[
    "list-panes",
    "-a",
    "-F",
    "p\t#{pane_tty}\t#{pane_id}\t#{window_id}\t#{session_id}\t#{window_index}\t#{session_name}",
    ";",
    "list-clients",
    "-F",
    "c\t#{client_name}\t#{client_tty}\t#{client_pid}\t#{session_id}\t#{client_activity}\t#{client_control_mode}",
];

/// How long a server may take to answer. One that is stopped (`kill -STOP`) accepts
/// the connection and never replies.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);

/// What the server on `socket` reports, or `None` when nobody answers (a socket left
/// behind by a server that exited).
pub fn query(socket: &Path) -> Option<Server> {
    let text = run(socket, LIST).ok()?;
    let (panes, clients) = parse_list(&text);
    Some(Server {
        socket: socket.to_path_buf(),
        panes,
        clients,
    })
}

fn parse_list(text: &str) -> (Vec<Pane>, Vec<Client>) {
    let mut panes = Vec::new();
    let mut clients = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("p\t") {
            panes.extend(parse_pane(rest));
        } else if let Some(rest) = line.strip_prefix("c\t") {
            clients.extend(parse_client(rest));
        }
    }
    (panes, clients)
}

fn parse_pane(line: &str) -> Option<Pane> {
    let fields: Vec<&str> = line.splitn(6, '\t').collect();
    let [tty, id, window, session, index, name] = fields.as_slice() else {
        return None;
    };
    let ok = terminal::is_tty(tty)
        && is_id(id, '%')
        && is_id(window, '@')
        && is_id(session, '$')
        && is_number(index);
    ok.then(|| Pane {
        tty: tty.to_string(),
        id: id.to_string(),
        window: window.to_string(),
        session: session.to_string(),
        window_index: index.to_string(),
        session_name: name.to_string(),
    })
}

fn parse_client(line: &str) -> Option<Client> {
    let fields: Vec<&str> = line.splitn(6, '\t').collect();
    let [name, tty, pid, session, activity, control] = fields.as_slice() else {
        return None;
    };
    let named = terminal::is_tty(name) || name.strip_prefix("client-").is_some_and(is_number);
    let ok = named && (tty.is_empty() || terminal::is_tty(tty)) && is_id(session, '$');
    let pid: i64 = pid.parse().ok().filter(|&p| p > 0)?;
    ok.then(|| Client {
        name: name.to_string(),
        tty: tty.to_string(),
        pid,
        session: session.to_string(),
        // Missing from old tmux versions: then every client counts as equally recent.
        activity: activity.parse().unwrap_or(0),
        control: *control == "1",
    })
}

/// True for a tmux id: `sigil` then digits (`%3`, `@2`, `$1`).
fn is_id(s: &str, sigil: char) -> bool {
    s.strip_prefix(sigil).is_some_and(is_number)
}

pub fn is_pane_id(s: &str) -> bool {
    is_id(s, '%')
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The socket of the server cck runs inside, from `$TMUX` (`<socket>,<pid>,<session>`).
pub fn socket_from_env(tmux: &str) -> Option<PathBuf> {
    let mut fields = tmux.rsplitn(3, ',');
    let (session, pid, socket) = (fields.next()?, fields.next()?, fields.next()?);
    let ok = session.parse::<i64>().is_ok() && is_number(pid) && socket.starts_with('/');
    ok.then(|| PathBuf::from(socket))
}

/// Where tmux keeps this user's sockets: `${TMUX_TMPDIR:-/tmp}/tmux-<uid>`, with
/// symbolic links resolved as tmux resolves them (`/tmp` is `/private/tmp` on macOS).
pub fn socket_dir(tmpdir: Option<&OsStr>, uid: u32) -> PathBuf {
    let base = tmpdir
        .filter(|d| !d.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let base = base.canonicalize().unwrap_or(base);
    base.join(format!("tmux-{uid}"))
}

/// Servers beyond this many are not asked.
const MAX_SERVERS: usize = 32;

/// Sockets of this user's tmux servers: `own` (the one cck runs in) first, then those
/// in `dir`, where `tmux -L <name>` puts them. `dir` is only read when it belongs to
/// `uid` and is closed to others, which tmux itself insists on.
pub fn sockets(own: Option<&Path>, dir: &Path, uid: u32) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = own
        .map(|s| s.canonicalize().unwrap_or_else(|_| s.to_path_buf()))
        .into_iter()
        .collect();
    let private = fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0);
    if private && let Ok(entries) = fs::read_dir(dir) {
        let mut more: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_socket()))
            .map(|e| e.path())
            .collect();
        more.sort();
        for s in more {
            if found.len() >= MAX_SERVERS {
                break;
            }
            if !found.contains(&s) {
                found.push(s);
            }
        }
    }
    found
}

/// Shows `pane` in client `client` (`None`: tmux picks the client of the pane cck
/// runs in): switches the client to the pane's session, then selects the pane's
/// window and the pane. Three commands rather than `switch-client -t %3`, which
/// needs tmux 3.1.
pub fn switch(socket: &Path, client: Option<&str>, pane: &Pane) -> Result<()> {
    run(socket, &switch_args(client, pane)).map(drop)
}

fn switch_args(client: Option<&str>, pane: &Pane) -> Vec<String> {
    let mut args = vec!["switch-client".to_string()];
    if let Some(c) = client {
        args.extend(["-c".into(), c.into()]);
    }
    args.extend(["-t".into(), pane.session.clone(), ";".into()]);
    args.extend(select_args(pane));
    args
}

/// Makes `pane` the one its session shows, so attaching lands on it.
pub fn select(socket: &Path, pane: &Pane) -> Result<()> {
    run(socket, &select_args(pane)).map(drop)
}

fn select_args(pane: &Pane) -> Vec<String> {
    vec![
        "select-window".into(),
        "-t".into(),
        // A window can be linked into several sessions: pick it in the pane's own.
        format!("{}:{}", pane.session, pane.window),
        ";".into(),
        "select-pane".into(),
        "-t".into(),
        pane.id.clone(),
    ]
}

/// `tmux -S <socket> attach-session -t <session>`.
pub fn attach_argv(socket: &Path, session: &str) -> Vec<OsString> {
    vec![
        "tmux".into(),
        "-S".into(),
        socket.into(),
        "attach-session".into(),
        "-t".into(),
        session.into(),
    ]
}

/// Runs `argv` in a new window of `session`, in `dir`, with `env` set. When the
/// command exits a login shell takes over, so the window stays open like a new tab.
///
/// The directory goes to the shell as an argument, not to `new-window -c`: tmux
/// expands formats there (`#{...}`, `#(...)`), so a `#` in a directory name would be
/// read as one. `-e` values and the command's arguments are taken as they are.
pub fn new_window(
    socket: &Path,
    session: &str,
    dir: &Path,
    env: &[(&str, OsString)],
    argv: &[OsString],
) -> Result<()> {
    run(socket, &new_window_args(session, dir, env, argv)).map(drop)
}

/// Changes to the directory in `$1`, runs the rest of its arguments, then the user's
/// shell (also when `cd` fails, which leaves its message on screen). The values
/// arrive as arguments, never as script text, so none can change what the script does.
const THEN_SHELL: &str = r#"cd -- "$1" && shift && "$@"; exec "${SHELL:-/bin/sh}" -l"#;

/// By path: tmux looks commands up on the `PATH` of the client that asks for the
/// window, here cck's.
const SH: &str = "/bin/sh";

fn new_window_args(
    session: &str,
    dir: &Path,
    env: &[(&str, OsString)],
    argv: &[OsString],
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["new-window".into()];
    for (name, value) in env {
        let mut pair = OsString::from(format!("{name}="));
        pair.push(value);
        args.extend(["-e".into(), pair]);
    }
    // `$1:` is the next free window number in session `$1`.
    let target = format!("{session}:");
    args.extend(["-t", &target, "--", SH, "-c", THEN_SHELL, "sh"].map(OsString::from));
    args.push(dir.into());
    args.extend(argv.iter().cloned());
    args
}

/// What pane `pane` shows, with colour and style sequences (`capture-pane -p -e`).
pub fn capture(socket: &Path, pane: &str) -> Result<String> {
    if !is_pane_id(pane) {
        bail!("not a pane id: {pane}");
    }
    run(socket, &["capture-pane", "-p", "-e", "-t", pane])
}

/// Pause between the text and Enter. Claude Code may take a moment to settle a long
/// paste; 0 to 0.5 s all worked, this leaves room.
const BEFORE_ENTER: Duration = Duration::from_millis(300);

/// Types `text` into pane `pane` literally, then presses Enter as a separate call.
pub fn type_line(socket: &Path, pane: &str, text: &str) -> Result<()> {
    if !is_pane_id(pane) {
        bail!("not a pane id: {pane}");
    }
    run(socket, &["send-keys", "-t", pane, "-l", "--", text])?;
    thread::sleep(BEFORE_ENTER);
    run(socket, &["send-keys", "-t", pane, "Enter"]).map(drop)
}

fn run(socket: &Path, args: &[impl AsRef<OsStr>]) -> Result<String> {
    let mut cmd = Command::new("tmux");
    // -u: outside tmux and without a UTF-8 locale, tmux prints every tab and
    // non-ASCII character as `_`, which would leave nothing to read.
    cmd.arg("-u").arg("-S").arg(socket).args(args);
    let out = output_within(cmd, ANSWER_WITHIN)?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `cmd.output()`, but the command is killed if it has not finished within `limit`.
fn output_within(mut cmd: Command, limit: Duration) -> io::Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes while waiting, so a long answer cannot fill one and stall tmux.
    let readers = [
        child.stdout.take().map(drain),
        child.stderr.take().map(drain),
    ];
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "tmux did not answer",
            ));
        }
        thread::sleep(Duration::from_millis(5));
    };
    let [stdout, stderr] =
        readers.map(|r| r.and_then(|handle| handle.join().ok()).unwrap_or_default());
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn drain(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(tty: &str, id: &str, window: &str, session: &str) -> Pane {
        Pane {
            tty: tty.into(),
            id: id.into(),
            window: window.into(),
            session: session.into(),
            window_index: "0".into(),
            session_name: "work".into(),
        }
    }

    #[test]
    fn reads_panes_and_clients_and_drops_odd_lines() {
        let text = "p\t/dev/ttys011\t%2\t@2\t$1\t0\tb\n\
                    p\t/dev/pts/3\t%0\t@0\t$0\t1\tmy\twork\n\
                    p\t/dev/ttys012\t2\t@2\t$1\t0\tno sigil\n\
                    p\t/etc/passwd\t%5\t@2\t$1\t0\tnot a tty\n\
                    p\t/dev/ttys013\t%6\t@2\t$1;kill-server\t0\tbad session\n\
                    p\t/dev/ttys014\t%7\n\
                    c\t/dev/ttys004\t/dev/ttys004\t4242\t$0\t1796816702\t0\n\
                    c\tclient-25697\t\t25697\t$1\t1796816700\t1\n\
                    c\tclient-x\t\t1\t$1\t0\t0\n\
                    c\t/dev/ttys009\t/dev/ttys009\t0\t$1\t0\t0\n\
                    c\t/dev/ttys008\t/dev/ttys008\t77\t$1\t\t\n\
                    something else\n";
        let (panes, clients) = parse_list(text);
        assert_eq!(
            panes,
            [
                Pane {
                    window_index: "0".into(),
                    session_name: "b".into(),
                    ..pane("/dev/ttys011", "%2", "@2", "$1")
                },
                Pane {
                    window_index: "1".into(),
                    // A tab in a name stays in the name.
                    session_name: "my\twork".into(),
                    ..pane("/dev/pts/3", "%0", "@0", "$0")
                },
            ]
        );
        let names: Vec<_> = clients.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["/dev/ttys004", "client-25697", "/dev/ttys008"]);
        assert_eq!(clients[0].pid, 4242);
        assert_eq!(clients[0].activity, 1796816702);
        assert!(!clients[0].control);
        assert!(clients[1].control && clients[1].tty.is_empty());
        // Formats an old tmux does not know come out empty.
        assert_eq!((clients[2].activity, clients[2].control), (0, false));
    }

    #[test]
    fn picks_the_client_used_last() {
        let client = |name: &str, session: &str, activity| Client {
            name: name.into(),
            tty: name.into(),
            pid: 1,
            session: session.into(),
            activity,
            control: false,
        };
        let s = Server {
            socket: "/s".into(),
            panes: vec![pane("/dev/ttys001", "%1", "@1", "$0")],
            clients: vec![
                client("/dev/ttys004", "$0", 10),
                client("/dev/ttys005", "$0", 30),
                client("/dev/ttys006", "$1", 50),
            ],
        };
        assert_eq!(s.latest_client("$0").unwrap().name, "/dev/ttys005");
        assert_eq!(s.latest_client("$2"), None);
        assert_eq!(s.pane_on("/dev/ttys001").unwrap().id, "%1");
        assert_eq!(s.pane_on("/dev/ttys002"), None);
    }

    #[test]
    fn reads_the_socket_from_the_environment() {
        assert_eq!(
            socket_from_env("/private/tmp/tmux-501/default,25678,1"),
            Some(PathBuf::from("/private/tmp/tmux-501/default"))
        );
        // A path may itself contain commas: only the last two fields are numbers.
        assert_eq!(
            socket_from_env("/tmp/a,b/sock,1,0"),
            Some(PathBuf::from("/tmp/a,b/sock"))
        );
        assert_eq!(socket_from_env(""), None);
        assert_eq!(socket_from_env("relative/sock,1,0"), None);
        assert_eq!(socket_from_env("/tmp/sock,x,0"), None);
        assert_eq!(socket_from_env("/tmp/sock"), None);
    }

    #[test]
    fn finds_sockets_only_in_a_private_directory() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let uid = unsafe { libc::getuid() };
        let dir = socket_dir(Some(root.as_os_str()), uid);
        assert_eq!(dir, root.join(format!("tmux-{uid}")));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let _b = UnixListener::bind(dir.join("b")).unwrap();
        let _a = UnixListener::bind(dir.join("a")).unwrap();
        fs::write(dir.join("not-a-socket"), "").unwrap();
        let own = dir.join("b");

        assert_eq!(sockets(None, &dir, uid), [dir.join("a"), dir.join("b")]);
        // The server cck runs in comes first and only once.
        assert_eq!(
            sockets(Some(&own), &dir, uid),
            [dir.join("b"), dir.join("a")]
        );
        // tmux refuses a directory others may use; so does cck.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(sockets(Some(&own), &dir, uid), [own]);
        assert_eq!(
            sockets(None, &dir, uid.wrapping_add(1)),
            Vec::<PathBuf>::new()
        );
        assert!(sockets(None, &root.join("missing"), uid).is_empty());
    }

    #[test]
    fn values_are_arguments_of_their_own() {
        let p = pane("/dev/ttys001", "%3", "@2", "$1");
        assert_eq!(
            switch_args(Some("/dev/ttys004"), &p),
            [
                "switch-client",
                "-c",
                "/dev/ttys004",
                "-t",
                "$1",
                ";",
                "select-window",
                "-t",
                "$1:@2",
                ";",
                "select-pane",
                "-t",
                "%3"
            ]
        );
        assert_eq!(switch_args(None, &p)[..3], ["switch-client", "-t", "$1"]);

        let dir = Path::new("/w/my dir #{session_name} #(id); rm -rf ~");
        let argv: Vec<OsString> = ["/bin/claude", "--resume", "$(id)'"]
            .map(OsString::from)
            .into();
        let env = [("CLAUDE_CONFIG_DIR", OsString::from("/c fg"))];
        let args = new_window_args("$1", dir, &env, &argv);
        let expected: Vec<OsString> = [
            "new-window",
            "-e",
            "CLAUDE_CONFIG_DIR=/c fg",
            "-t",
            "$1:",
            "--",
            "/bin/sh",
            "-c",
            THEN_SHELL,
            "sh",
            "/w/my dir #{session_name} #(id); rm -rf ~",
            "/bin/claude",
            "--resume",
            "$(id)'",
        ]
        .map(OsString::from)
        .into();
        assert_eq!(args, expected);
        // No value ends up in the script text.
        for value in [
            "my dir",
            "session_name",
            "claude",
            "--resume",
            "$(id)",
            "fg",
        ] {
            assert!(!THEN_SHELL.contains(value), "{value}");
        }
        assert_eq!(
            attach_argv(Path::new("/tmp/tmux-1/default"), "$4"),
            [
                "tmux",
                "-S",
                "/tmp/tmux-1/default",
                "attach-session",
                "-t",
                "$4"
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn gives_up_on_a_command_that_hangs() {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        let start = Instant::now();
        let err = output_within(cmd, Duration::from_millis(100)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(4));

        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo out; echo err >&2; exit 3"]);
        let out = output_within(cmd, Duration::from_secs(5)).unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, b"err\n");
    }

    /// Types into a pane of a private tmux server (own socket, no config) that runs
    /// `cat`, never into a real pane. Skipped without tmux.
    #[test]
    fn types_a_line_into_a_private_server() {
        struct Server(PathBuf);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = Command::new("tmux")
                    .arg("-S")
                    .arg(&self.0)
                    .arg("kill-server")
                    .env_remove("TMUX")
                    .output();
            }
        }
        let dir = tempfile::Builder::new()
            .prefix("cck")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("s");
        let started = Command::new("tmux")
            .arg("-S")
            .arg(&socket)
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-x",
                "80",
                "-y",
                "10",
                "cat",
            ])
            .env_remove("TMUX")
            .output();
        if !started.is_ok_and(|o| o.status.success()) {
            eprintln!("tmux not available: skipped");
            return;
        }
        let _guard = Server(socket.clone());
        let panes = query(&socket).unwrap().panes;
        assert_eq!(panes.len(), 1);
        let id = panes[0].id.clone();
        type_line(&socket, &id, "/resume 0123abcd-beef").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // cat echoes the line once the Enter has arrived: it shows twice.
            let screen = capture(&socket, &id).unwrap();
            if screen.matches("/resume 0123abcd-beef").count() == 2 {
                break;
            }
            assert!(Instant::now() < deadline, "not typed: {screen:?}");
            thread::sleep(Duration::from_millis(50));
        }
        assert!(capture(&socket, "not-a-pane").is_err());
        assert!(type_line(&socket, "$1", "x").is_err());
    }
}
