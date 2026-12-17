//! Where a session's terminal is and how to get there: a tmux pane, an iTerm2 tab or
//! a tab of macOS Terminal. Everything is looked up first (a [`Probe`]); [`route`]
//! and [`opener`] then decide without side effects, so tests need no terminals.
//!
//! The rule: to reach a session that runs, look at where *it* is; to open a new tab,
//! look at where *cck* is.

use super::iterm;
use super::procs::{self, Proc};
use super::tmux::{self, Pane, Server};
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The terminal device of process `pid` (`/dev/ttys004`), or `None` if it has none.
pub fn tty_of(pid: i64) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "tty=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    tty_path(String::from_utf8_lossy(&out.stdout).trim())
}

/// `/dev/<name>` for a terminal name as `ps` prints it (`ttys004`, `pts/3`); `None`
/// for `??` (no terminal) and anything unexpected.
pub fn tty_path(name: &str) -> Option<String> {
    let rest = name
        .strip_prefix("tty")
        .or_else(|| name.strip_prefix("pts/"))?;
    let ok = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| format!("/dev/{name}"))
}

/// True for a terminal device as `tty_of` and tmux give it: `/dev/ttys004`, `/dev/pts/3`.
pub fn is_tty(path: &str) -> bool {
    path.strip_prefix("/dev/")
        .is_some_and(|name| tty_path(name).is_some())
}

/// The app a process runs under, found among its ancestors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    ITerm,
    TerminalApp,
    /// A tmux server: the process runs in a pane.
    Tmux,
    Unknown,
}

/// Parts of the command lines of iTerm2's processes: the app, and the server that
/// keeps its sessions (`~/Library/Application Support/iTerm2/iTermServer-3.5.0`).
const ITERM_MARKS: &[&str] = &["/iTerm.app/Contents/MacOS/", "/iTerm2/iTermServer-"];
const ITERM_APP: &str = "/iTerm.app/Contents/MacOS/iTerm2";
const TERMINAL_APP: &str = "/Terminal.app/Contents/MacOS/Terminal";

/// The app process `pid` runs under, from its parent upwards (`pid` itself may be
/// a tmux client, which is not the server it shows).
pub fn host_of(pid: i64, procs: &[Proc]) -> Host {
    let by_pid: HashMap<i32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let Some(mut cur) = i32::try_from(pid)
        .ok()
        .and_then(|pid| by_pid.get(&pid))
        .map(|p| p.ppid)
    else {
        return Host::Unknown;
    };
    let mut seen = HashSet::new();
    while let Some(p) = by_pid.get(&cur) {
        let program = p.command.split_whitespace().next().unwrap_or("");
        if program.rsplit('/').next() == Some("tmux") {
            return Host::Tmux;
        }
        if ITERM_MARKS.iter().any(|m| p.command.contains(m)) {
            return Host::ITerm;
        }
        if p.command.contains(TERMINAL_APP) {
            return Host::TerminalApp;
        }
        if !seen.insert(cur) || p.ppid == cur {
            break;
        }
        cur = p.ppid;
    }
    Host::Unknown
}

/// A tab of a GUI terminal, named by its terminal device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    ITerm(String),
    Terminal(String),
}

/// What cck found out about terminals, at one moment.
#[derive(Debug, Default)]
pub struct Probe {
    /// The tmux servers that answered.
    pub servers: Vec<Server>,
    /// The tmux pane cck runs in: its server's socket and the pane's id.
    pub own: Option<(PathBuf, String)>,
    /// cck runs inside tmux (`$TMUX` is set), even if its server did not answer.
    pub inside_tmux: bool,
    /// cck runs in iTerm2.
    pub in_iterm: bool,
    /// The process table, to tell which app a process runs under.
    pub procs: Vec<Proc>,
}

impl Probe {
    /// What [`route`] needs: every tmux server of this user and the process table.
    pub fn gather() -> Probe {
        Probe::look(true)
    }

    /// What [`opener`] needs: only the tmux server cck runs in.
    pub fn own_only() -> Probe {
        Probe::look(false)
    }

    fn look(everything: bool) -> Probe {
        let own_socket = std::env::var("TMUX")
            .ok()
            .and_then(|v| tmux::socket_from_env(&v))
            .map(|s| s.canonicalize().unwrap_or(s));
        let own_pane = std::env::var("TMUX_PANE")
            .ok()
            .filter(|p| tmux::is_pane_id(p));
        let sockets = if everything {
            // SAFETY: getuid() has no preconditions and cannot fail.
            let uid = unsafe { libc::getuid() };
            let dir = tmux::socket_dir(std::env::var_os("TMUX_TMPDIR").as_deref(), uid);
            tmux::sockets(own_socket.as_deref(), &dir, uid)
        } else {
            own_socket.iter().cloned().collect()
        };
        let servers: Vec<Server> = sockets.iter().filter_map(|s| tmux::query(s)).collect();
        let own = own_socket.zip(own_pane).filter(|(socket, pane)| {
            servers
                .iter()
                .any(|s| s.socket == *socket && s.pane(pane).is_some())
        });
        Probe {
            servers,
            own,
            inside_tmux: std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()),
            in_iterm: iterm::inside(),
            procs: if everything {
                procs::list().unwrap_or_default()
            } else {
                Vec::new()
            },
        }
    }

    fn running(&self, app: &str) -> bool {
        self.procs.iter().any(|p| p.command.contains(app))
    }

    /// `tab`, if its app is running: an app that is not would be started by asking it.
    fn open(&self, tab: Tab) -> Option<Tab> {
        let app = match tab {
            Tab::ITerm(_) => ITERM_APP,
            Tab::Terminal(_) => TERMINAL_APP,
        };
        self.running(app).then_some(tab)
    }
}

/// How to get to a session that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Show `pane` in tmux client `client` (`None`: the client cck runs in), then
    /// bring forward `outer`, the tab that client runs in.
    Tmux {
        socket: PathBuf,
        pane: Pane,
        client: Option<String>,
        outer: Option<Tab>,
    },
    /// Bring forward the tab it runs in.
    Tab(Tab),
    /// It runs in a tmux session no client shows: attach to that.
    Attach { socket: PathBuf, pane: Pane },
    /// Like `Attach`, but cck itself runs inside tmux (another server, or its own
    /// when that did not answer), where attaching would nest tmux: only the command
    /// can be handed over.
    Elsewhere { socket: PathBuf, pane: Pane },
    /// It runs in tmux, in a server cck could not reach.
    LostTmux,
    /// Nothing cck can switch to.
    Unreachable,
}

/// Decides how to get to process `pid` on terminal `tty`: through the tmux pane on
/// that terminal if there is one, otherwise through the app the process runs under.
pub fn route(pid: i64, tty: Option<&str>, p: &Probe) -> Route {
    if let Some(t) = tty {
        for server in &p.servers {
            if let Some(pane) = server.pane_on(t) {
                return in_tmux(server, pane, p);
            }
        }
    }
    let host = host_of(pid, &p.procs);
    let Some(t) = tty else {
        return Route::Unreachable;
    };
    let tab = match host {
        Host::Tmux => return Route::LostTmux,
        Host::TerminalApp => Tab::Terminal(t.to_string()),
        // iTerm2 when unsure, as before there were other terminals to ask.
        Host::ITerm | Host::Unknown => Tab::ITerm(t.to_string()),
    };
    p.open(tab).map_or(Route::Unreachable, Route::Tab)
}

fn in_tmux(server: &Server, pane: &Pane, p: &Probe) -> Route {
    let socket = server.socket.clone();
    let pane = pane.clone();
    if let Some((own_socket, own_pane)) = &p.own
        && *own_socket == server.socket
    {
        // cck runs in this server: switch the client cck is shown in, already in front.
        let client = server
            .pane(own_pane)
            .and_then(|own| server.latest_client(&own.session))
            .map(|c| c.name.clone());
        return Route::Tmux {
            socket,
            pane,
            client,
            outer: None,
        };
    }
    if let Some(c) = server.latest_client(&pane.session) {
        // A control-mode client (`tmux -CC`) has no tab of its own to bring forward.
        let outer = if c.control || c.tty.is_empty() {
            None
        } else {
            tab_of(c.pid, &c.tty, p)
        };
        return Route::Tmux {
            socket,
            pane,
            client: Some(c.name.clone()),
            outer,
        };
    }
    // tmux itself refuses to attach where `$TMUX` is set.
    if p.own.is_some() || p.inside_tmux {
        Route::Elsewhere { socket, pane }
    } else {
        Route::Attach { socket, pane }
    }
}

/// The tab tmux client `pid` runs in, on terminal `tty`.
fn tab_of(pid: i64, tty: &str, p: &Probe) -> Option<Tab> {
    let tab = match host_of(pid, &p.procs) {
        // A client inside another tmux: no tab of its own.
        Host::Tmux => return None,
        Host::TerminalApp => Tab::Terminal(tty.to_string()),
        Host::ITerm | Host::Unknown => Tab::ITerm(tty.to_string()),
    };
    p.open(tab)
}

/// Where a command goes that should run in a new tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opener {
    /// A new window in the tmux session cck runs in.
    TmuxWindow { socket: PathBuf, session: String },
    /// A new iTerm2 tab.
    ITermTab,
    /// No tab can be opened: hand over the command.
    Clipboard,
}

/// Where a new tab opens: next to cck. macOS Terminal cannot open tabs by script.
pub fn opener(p: &Probe) -> Opener {
    if let Some((socket, pane)) = &p.own
        && let Some(own) = p
            .servers
            .iter()
            .find(|s| s.socket == *socket)
            .and_then(|s| s.pane(pane))
    {
        return Opener::TmuxWindow {
            socket: socket.clone(),
            session: own.session.clone(),
        };
    }
    if p.in_iterm {
        Opener::ITermTab
    } else {
        Opener::Clipboard
    }
}

/// Runs an AppleScript whose `run` handler gets `arg` as `item 1 of argv`.
pub fn osascript(script: &[&str], arg: &str) -> Result<String> {
    let out = osascript_command(script, arg)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The value goes in as an argument of the script's `run` handler, never into its
/// text, so a directory name or a command cannot change what the script does.
pub fn osascript_command(script: &[&str], arg: &str) -> Command {
    let mut cmd = Command::new("osascript");
    for line in script {
        cmd.arg("-e").arg(line);
    }
    cmd.arg(arg);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::tmux::Client;

    #[test]
    fn terminal_names() {
        assert_eq!(tty_path("ttys004").as_deref(), Some("/dev/ttys004"));
        assert_eq!(tty_path("pts/3").as_deref(), Some("/dev/pts/3"));
        assert_eq!(tty_path("??"), None);
        assert_eq!(tty_path(""), None);
        assert_eq!(tty_path("tty"), None);
        assert_eq!(tty_path("ttys0/../x"), None);
        assert_eq!(tty_path("pts/3 x"), None);
        assert!(is_tty("/dev/ttys004") && is_tty("/dev/pts/12"));
        assert!(!is_tty("ttys004") && !is_tty("/dev/null") && !is_tty("/dev/pts/../sda"));
    }

    fn proc(pid: i32, ppid: i32, command: &str) -> Proc {
        Proc {
            pid,
            ppid,
            pgid: pid,
            start: String::new(),
            command: command.into(),
        }
    }

    /// A process table: iTerm2 with a shell running `claude` (pid 10) and a tmux
    /// client (pid 11); Terminal with a shell running `claude` (pid 20) and a tmux
    /// client (pid 21); a tmux server with `claude` in a pane (pid 30).
    fn table() -> Vec<Proc> {
        vec![
            proc(1, 0, "/sbin/launchd"),
            proc(2, 1, "/Applications/iTerm.app/Contents/MacOS/iTerm2"),
            proc(
                3,
                2,
                "/Users/me/Library/Application Support/iTerm2/iTermServer-3.7.4 /Users/me/x.socket",
            ),
            proc(
                4,
                3,
                "/usr/bin/login -fpl me /Applications/iTerm.app/Contents/MacOS/ShellLauncher --launch_shell",
            ),
            proc(5, 4, "-zsh"),
            proc(10, 5, "claude"),
            proc(11, 5, "tmux attach"),
            proc(
                12,
                1,
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
            ),
            proc(13, 12, "login -pf me"),
            proc(14, 13, "-zsh"),
            proc(20, 14, "claude --resume x"),
            proc(21, 14, "/opt/homebrew/bin/tmux -L work attach"),
            proc(25, 1, "tmux new-session -s work"),
            proc(26, 25, "-zsh"),
            proc(30, 26, "claude"),
            proc(40, 40, "loop"),
        ]
    }

    #[test]
    fn finds_the_app_a_process_runs_under() {
        let t = table();
        assert_eq!(host_of(10, &t), Host::ITerm);
        assert_eq!(host_of(11, &t), Host::ITerm); // a client is not its own server
        assert_eq!(host_of(20, &t), Host::TerminalApp);
        assert_eq!(host_of(21, &t), Host::TerminalApp);
        assert_eq!(host_of(30, &t), Host::Tmux);
        assert_eq!(host_of(40, &t), Host::Unknown); // its own parent
        assert_eq!(host_of(99, &t), Host::Unknown);
        assert_eq!(host_of(-1, &t), Host::Unknown);
        assert_eq!(host_of(10, &[]), Host::Unknown);
    }

    fn pane(tty: &str, id: &str, session: &str) -> Pane {
        Pane {
            tty: tty.into(),
            id: id.into(),
            window: "@1".into(),
            session: session.into(),
            window_index: "1".into(),
            session_name: "work".into(),
        }
    }

    fn client(name: &str, pid: i64, session: &str, activity: u64) -> Client {
        Client {
            name: name.into(),
            tty: if name.starts_with("/dev/") {
                name.into()
            } else {
                String::new()
            },
            pid,
            session: session.into(),
            activity,
            control: false,
        }
    }

    /// One server: the target pane on ttys030 in session `$0`, cck's pane on ttys031
    /// in session `$1`.
    fn server(clients: Vec<Client>) -> Server {
        Server {
            socket: "/tmp/tmux-1/default".into(),
            panes: vec![
                pane("/dev/ttys030", "%0", "$0"),
                pane("/dev/ttys031", "%1", "$1"),
            ],
            clients,
        }
    }

    fn probe(servers: Vec<Server>, own: Option<(&str, &str)>) -> Probe {
        Probe {
            servers,
            inside_tmux: own.is_some(),
            own: own.map(|(s, p)| (PathBuf::from(s), p.to_string())),
            in_iterm: false,
            procs: table(),
        }
    }

    const TARGET: Option<&str> = Some("/dev/ttys030");

    #[test]
    fn inside_the_same_tmux_server_switches_cck_s_own_client() {
        let s = server(vec![
            client("/dev/ttys041", 11, "$1", 100),
            client("/dev/ttys042", 21, "$1", 50),
            client("/dev/ttys043", 11, "$0", 200),
        ]);
        let p = probe(vec![s], Some(("/tmp/tmux-1/default", "%1")));
        assert_eq!(
            route(30, TARGET, &p),
            Route::Tmux {
                socket: "/tmp/tmux-1/default".into(),
                pane: pane("/dev/ttys030", "%0", "$0"),
                client: Some("/dev/ttys041".into()),
                outer: None,
            }
        );
    }

    #[test]
    fn from_outside_switches_the_client_showing_it_and_raises_its_tab() {
        let s = server(vec![
            client("/dev/ttys041", 11, "$0", 10),
            client("/dev/ttys042", 21, "$0", 20),
        ]);
        let p = probe(vec![s], None);
        let Route::Tmux {
            client: picked,
            outer,
            ..
        } = route(30, TARGET, &p)
        else {
            panic!("not a tmux route");
        };
        assert_eq!(picked.as_deref(), Some("/dev/ttys042"));
        assert_eq!(outer, Some(Tab::Terminal("/dev/ttys042".into())));

        // In iTerm2 the client's tab is an iTerm2 tab.
        let s = server(vec![client("/dev/ttys041", 11, "$0", 10)]);
        let Route::Tmux { outer, .. } = route(30, TARGET, &probe(vec![s], None)) else {
            panic!("not a tmux route");
        };
        assert_eq!(outer, Some(Tab::ITerm("/dev/ttys041".into())));

        // An app that is not running is not asked (that would start it).
        let mut p = probe(
            vec![server(vec![client("/dev/ttys042", 21, "$0", 1)])],
            None,
        );
        p.procs.retain(|x| !x.command.contains(".app/"));
        let Route::Tmux { outer, .. } = route(30, TARGET, &p) else {
            panic!("not a tmux route");
        };
        assert_eq!(outer, None);
    }

    #[test]
    fn a_control_mode_client_is_switched_without_a_tab() {
        let mut c = client("client-77", 11, "$0", 1);
        c.control = true;
        let p = probe(vec![server(vec![c])], None);
        let Route::Tmux { client, outer, .. } = route(30, TARGET, &p) else {
            panic!("not a tmux route");
        };
        assert_eq!((client.as_deref(), outer), (Some("client-77"), None));
    }

    #[test]
    fn a_session_no_client_shows_is_attached_or_handed_over() {
        let s = server(vec![client("/dev/ttys041", 11, "$1", 10)]);
        let target = pane("/dev/ttys030", "%0", "$0");
        let socket = PathBuf::from("/tmp/tmux-1/default");
        assert_eq!(
            route(30, TARGET, &probe(vec![s.clone()], None)),
            Route::Attach {
                socket: socket.clone(),
                pane: target.clone()
            }
        );
        // Inside tmux, even with no answer from its own server: no attaching either.
        let mut p = probe(vec![s.clone()], None);
        p.inside_tmux = true;
        assert_eq!(
            route(30, TARGET, &p),
            Route::Elsewhere {
                socket: socket.clone(),
                pane: target.clone()
            }
        );
        // cck in another server: attaching from there would nest tmux.
        let other = Server {
            socket: "/tmp/tmux-1/other".into(),
            panes: vec![pane("/dev/ttys050", "%9", "$0")],
            clients: vec![],
        };
        let p = probe(vec![other, s], Some(("/tmp/tmux-1/other", "%9")));
        assert_eq!(
            route(30, TARGET, &p),
            Route::Elsewhere {
                socket,
                pane: target
            }
        );
    }

    #[test]
    fn outside_tmux_the_app_it_runs_under_decides() {
        let p = probe(vec![], None);
        assert_eq!(
            route(10, Some("/dev/ttys005"), &p),
            Route::Tab(Tab::ITerm("/dev/ttys005".into()))
        );
        assert_eq!(
            route(20, Some("/dev/ttys014"), &p),
            Route::Tab(Tab::Terminal("/dev/ttys014".into()))
        );
        // Unknown app: iTerm2 is asked, as before, if it runs.
        assert_eq!(
            route(99, Some("/dev/ttys099"), &p),
            Route::Tab(Tab::ITerm("/dev/ttys099".into()))
        );
        // In a tmux server none of the known sockets lead to.
        assert_eq!(route(30, Some("/dev/ttys030"), &p), Route::LostTmux);
        assert_eq!(route(10, None, &p), Route::Unreachable);

        let mut quiet = probe(vec![], None);
        quiet.procs.retain(|x| !x.command.contains(".app/"));
        assert_eq!(route(99, Some("/dev/ttys099"), &quiet), Route::Unreachable);
        assert_eq!(route(20, Some("/dev/ttys014"), &quiet), Route::Unreachable);
    }

    #[test]
    fn new_tabs_open_next_to_cck() {
        let s = server(vec![]);
        let mut p = probe(vec![s], Some(("/tmp/tmux-1/default", "%1")));
        p.in_iterm = true;
        assert_eq!(
            opener(&p),
            Opener::TmuxWindow {
                socket: "/tmp/tmux-1/default".into(),
                session: "$1".into()
            }
        );
        // The pane cck claims to run in is not there: not in tmux after all.
        p.own = Some(("/tmp/tmux-1/default".into(), "%7".into()));
        assert_eq!(opener(&p), Opener::ITermTab);
        p.in_iterm = false;
        assert_eq!(opener(&p), Opener::Clipboard);
    }

    #[test]
    fn script_values_are_arguments() {
        let cmd = osascript_command(&["on run argv", "end run"], "/dev/ttys004");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["-e", "on run argv", "-e", "end run", "/dev/ttys004"]);
    }
}
