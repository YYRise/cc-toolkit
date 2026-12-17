//! Switching Claude Code to another session of its directory by typing `/resume <id>`
//! into the terminal that hosts it. Claude Code queues what is typed while a turn
//! runs and executes it as a command when the turn ends, so the switch happens in
//! place.
//!
//! Typing into a terminal is the one thing here that can hit the wrong target, so
//! every step is conservative: the text is `/resume ` plus an id read from disk and
//! checked to be hex digits and dashes, the target is the pane or tab whose terminal
//! device is the one of the `claude` process that runs this command, and anything
//! unclear (an input box that may hold text, several matches, a failed step) means
//! nothing is typed. Lookups and decisions are pure functions over text, so tests
//! need no terminal.

use super::iterm;
use super::terminal::{Probe, tty_path};
use super::tmux;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;

/// The longest id accepted. Session ids are UUIDs (36 characters).
const MAX_ID_LEN: usize = 64;
const MIN_ID_LEN: usize = 8;

/// What to type: `/resume <id>`, or `None` unless `id` is made of hex digits and
/// dashes only and has a sensible length.
pub fn resume_line(id: &str) -> Option<String> {
    let ok = (MIN_ID_LEN..=MAX_ID_LEN).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    ok.then(|| format!("/resume {id}"))
}

/// The terminal device of the nearest ancestor of `start` whose program is `claude`,
/// from `ps -axo pid=,ppid=,tty=,comm=` output. The command that runs this has no
/// terminal of its own; the `claude` above it has. `None` without such an ancestor,
/// or if it has no terminal.
pub fn claude_tty(ps: &str, start: i32) -> Option<String> {
    struct Row<'a> {
        ppid: i32,
        tty: &'a str,
        comm: &'a str,
    }
    let mut rows = std::collections::HashMap::new();
    for line in ps.lines() {
        let mut rest = line;
        let mut fields = [""; 3];
        for f in &mut fields {
            let t = rest.trim_start();
            let end = t.find(char::is_whitespace).unwrap_or(t.len());
            (*f, rest) = t.split_at(end);
        }
        let [pid, ppid, tty] = fields;
        let comm = rest.trim();
        if comm.is_empty() {
            continue;
        }
        if let (Ok(pid), Ok(ppid)) = (pid.parse::<i32>(), ppid.parse::<i32>()) {
            rows.insert(pid, Row { ppid, tty, comm });
        }
    }
    let mut cur = start;
    let mut seen = HashSet::new();
    while cur > 1 && seen.insert(cur) {
        let row = rows.get(&cur)?;
        if row.comm.rsplit('/').next() == Some("claude") {
            return tty_path(row.tty);
        }
        cur = row.ppid;
    }
    None
}

/// True if the prompt box on `screen` (what the terminal shows, as text, with SGR
/// sequences when taken by `tmux capture-pane -e`) is empty. When unsure: false.
///
/// The box sits between the last two rules (lines of `─`) and holds one line that
/// starts with `❯`. Text after it counts as typed unless it is dim: Claude Code draws
/// its suggestions and the queued-messages hint dim. A screen without SGR sequences
/// cannot tell, so a suggestion reads as typed text there; that is the safe side.
pub fn input_box_empty(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    let plain: Vec<String> = lines.iter().map(|l| strip_sgr(l)).collect();
    let rules: Vec<usize> = plain
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let t = l.trim_end();
            t.chars().count() >= 20 && t.chars().all(|c| c == '─')
        })
        .map(|(i, _)| i)
        .collect();
    let [.., top, bottom] = rules.as_slice() else {
        return false;
    };
    if bottom - top != 2 {
        return false;
    }
    let first = top + 1;
    if !plain[first].starts_with('❯') {
        return false;
    }
    typed_after_prompt(lines[first]).is_empty()
}

/// Text after the `❯` of `line` that is not dim, without surrounding whitespace.
fn typed_after_prompt(line: &str) -> String {
    let mut out = String::new();
    let mut dim = false;
    let mut seen_prompt = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                let mut params = String::new();
                let mut last = None;
                for n in chars.by_ref() {
                    if n.is_ascii_digit() || n == ';' {
                        params.push(n);
                    } else {
                        last = Some(n);
                        break;
                    }
                }
                if last == Some('m') {
                    // An empty list is a reset.
                    let list = if params.is_empty() { "0" } else { &params };
                    for p in list.split(';') {
                        match p {
                            "0" | "" | "22" => dim = false,
                            "2" => dim = true,
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }
        if !seen_prompt {
            seen_prompt = c == '❯';
            continue;
        }
        if !dim {
            out.push(c);
        }
    }
    out.trim().to_string()
}

fn strip_sgr(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Where Claude Code's terminal is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    Tmux { socket: PathBuf, pane: String },
    ITerm { tty: String },
}

/// The terminal to type into: the one whose device is `tty`, the one of the `claude`
/// process. In tmux (`tmux_env`: `$TMUX` or `$TMUX_PANE` is set) that is the pane
/// cck runs in, and only if its device is `tty` and no other pane has it; iTerm2's
/// `$ITERM_SESSION_ID` is not looked at (tmux passes on a stale one), the tab is
/// found by `tty` later. Anything else: `None`.
pub fn destination(tty: &str, probe: &Probe, tmux_env: bool) -> Option<Dest> {
    if tmux_env {
        let (socket, pane) = probe.own.as_ref()?;
        let server = probe.servers.iter().find(|s| s.socket == *socket)?;
        let own = server.pane(pane)?;
        let same_tty = server.panes.iter().filter(|p| p.tty == tty).count();
        return (own.tty == tty && same_tty == 1).then(|| Dest::Tmux {
            socket: socket.clone(),
            pane: pane.clone(),
        });
    }
    probe.in_iterm.then(|| Dest::ITerm {
        tty: tty.to_string(),
    })
}

/// How `--open` went when it tried to switch in place.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// `/resume <id>` and Enter were typed.
    Yes,
    /// Nothing was typed (unsupported terminal, box not empty, any failure).
    No,
}

/// Types `/resume <id>` and Enter into the terminal of the Claude Code that runs
/// this process, if that is safe. Never fails: whatever goes wrong is `Typed::No`.
pub fn resume_in_place(id: &str) -> Typed {
    match try_type(id) {
        Some(()) => Typed::Yes,
        None => Typed::No,
    }
}

fn try_type(id: &str) -> Option<()> {
    let line = resume_line(id)?;
    let ps = Command::new("ps")
        .args(["-axo", "pid=,ppid=,tty=,comm="])
        .env("LC_ALL", "C")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let ps = String::from_utf8_lossy(&ps.stdout);
    let tty = claude_tty(&ps, i32::try_from(std::process::id()).ok()?)?;
    let tmux_env = ["TMUX", "TMUX_PANE"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty()));
    match destination(&tty, &Probe::own_only(), tmux_env)? {
        Dest::Tmux { socket, pane } => {
            let screen = tmux::capture(&socket, &pane).ok()?;
            input_box_empty(&screen).then_some(())?;
            tmux::type_line(&socket, &pane, &line).ok()
        }
        Dest::ITerm { tty } => {
            let screen = iterm::contents(&tty).ok()??;
            input_box_empty(&screen).then_some(())?;
            iterm::type_line(&tty, &line).ok()?.then_some(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::tmux::{Pane, Server};

    const ID: &str = "0123abcd-0000-4000-8000-00000000beef";

    #[test]
    fn only_ids_from_disk_shaped_text_are_typed() {
        assert_eq!(resume_line(ID).unwrap(), format!("/resume {ID}"));
        for bad in [
            "",
            "abc",
            "0123abcd-0000-4000-8000-00000000beef\n",
            "0123abcd-0000-4000-8000-00000000beef; rm",
            "0123abcd 0000",
            "ghijklmn-0000",
            "../../etc/passwd",
            &"a".repeat(65),
        ] {
            assert_eq!(resume_line(bad), None, "{bad:?}");
        }
    }

    const PS: &str = "\
    1     0 ??       /sbin/launchd
  100     1 ??       /Applications/iTerm.app/Contents/MacOS/iTerm2
  200   100 ttys004  /usr/bin/login
  300   200 ttys004  -zsh
  400   300 ttys004  /Users/x/.local/bin/claude
  500   400 ??       /bin/zsh
  600   500 ??       /Users/x/bin/cck
  700   600 ??       /bin/zsh
  900     1 ??       /Users/me/Library/Application Support/claude
  901   900 ??       /bin/zsh
  950   300 ttys004  /Users/x/not-claude-code
  951   950 ttys004  sleep
";

    #[test]
    fn finds_the_tty_of_the_claude_above() {
        assert_eq!(claude_tty(PS, 600).as_deref(), Some("/dev/ttys004"));
        assert_eq!(claude_tty(PS, 500).as_deref(), Some("/dev/ttys004"));
        // The claude itself counts.
        assert_eq!(claude_tty(PS, 400).as_deref(), Some("/dev/ttys004"));
    }

    #[test]
    fn gives_up_without_a_claude_with_a_terminal() {
        // No claude above (only a shell chain).
        assert_eq!(claude_tty(PS, 951), None);
        // A claude without a terminal.
        assert_eq!(claude_tty(PS, 901), None);
        // Unknown pid, bad input, loops.
        assert_eq!(claude_tty(PS, 4242), None);
        assert_eq!(claude_tty("garbage\n\n", 5), None);
        assert_eq!(claude_tty("5 5 ttys001 /bin/sh\n", 5), None);
        assert_eq!(
            claude_tty("5 6 ttys001 /bin/sh\n6 5 ttys001 /bin/sh\n", 5),
            None
        );
    }

    fn box_screen(input: &str) -> String {
        let rule = "─".repeat(40);
        format!("some output\n\n{rule}\n{input}\n{rule}\n  status line\n")
    }

    #[test]
    fn plain_screens() {
        assert!(input_box_empty(&box_screen("❯ ")));
        assert!(input_box_empty(&box_screen("❯\u{a0}")));
        assert!(!input_box_empty(&box_screen("❯ abc")));
        assert!(!input_box_empty(&box_screen("❯ Try \"fix a bug\"")));
        // Not a prompt line.
        assert!(!input_box_empty(&box_screen("  1. Yes")));
        assert!(!input_box_empty(&box_screen("")));
    }

    #[test]
    fn needs_two_rules_and_one_line_between() {
        let rule = "─".repeat(40);
        assert!(!input_box_empty(""));
        assert!(!input_box_empty(&format!("x\n{rule}\n❯ \n")));
        assert!(!input_box_empty(&format!("{rule}\n❯ \nmore\n{rule}\n")));
        assert!(!input_box_empty(&format!("{rule}\n\n{rule}\n")));
        // A short run of dashes is no rule.
        assert!(!input_box_empty("──\n❯ \n──\n"));
        // Only the last two rules count.
        assert!(input_box_empty(&format!(
            "{rule}\ntext\n{rule}\n❯ \n{rule}\n"
        )));
        assert!(!input_box_empty(&format!(
            "{rule}\n❯ \n{rule}\ntext\n{rule}\n"
        )));
    }

    #[test]
    fn dim_text_is_not_typed_text() {
        // Hand-written, in the shape tmux prints.
        let e = |s: &str| box_screen(s);
        assert!(input_box_empty(&e("\x1b[39m❯\u{a0}")));
        assert!(input_box_empty(&e(
            "\x1b[39m❯\u{a0}\x1b[2msome hint\x1b[0m"
        )));
        assert!(input_box_empty(&e(
            "\x1b[38;5;246m❯\u{a0}\x1b[2m\x1b[39mhint text\x1b[0m"
        )));
        assert!(input_box_empty(&e("\x1b[39m❯ \x1b[2mhint\x1b[22m")));
        // Dim text that never ends still is dim.
        assert!(input_box_empty(&e("❯ \x1b[2mhint")));
        // Typed text, plain or coloured.
        assert!(!input_box_empty(&e("\x1b[38;5;246m❯\u{a0}\x1b[39mabc")));
        assert!(!input_box_empty(&e(
            "\x1b[39m❯\u{a0}\x1b[2mhint\x1b[0m typed"
        )));
        assert!(!input_box_empty(&e("❯ \x1b[2mhint\x1b[22m typed")));
        // A reset (`ESC[m`) ends dim.
        assert!(!input_box_empty(&e("❯ \x1b[2mhint\x1b[m typed")));
        // The rules may carry colour too.
        let rule = format!("\x1b[38;5;244m{}", "─".repeat(40));
        assert!(input_box_empty(&format!("x\n{rule}\n❯ \n{rule}\n")));
        assert!(!input_box_empty(&format!("x\n{rule}\n❯ q\n{rule}\n")));
    }

    fn pane(id: &str, tty: &str) -> Pane {
        Pane {
            tty: tty.into(),
            id: id.into(),
            window: "@1".into(),
            session: "$1".into(),
            window_index: "0".into(),
            session_name: "s".into(),
        }
    }

    fn probe(panes: Vec<Pane>, own: Option<&str>, in_iterm: bool) -> Probe {
        let socket = PathBuf::from("/tmp/sock");
        Probe {
            servers: vec![Server {
                socket: socket.clone(),
                panes,
                clients: vec![],
            }],
            own: own.map(|p| (socket, p.to_string())),
            inside_tmux: own.is_some(),
            in_iterm,
            procs: vec![],
        }
    }

    #[test]
    fn tmux_target_must_be_the_own_pane_on_the_claude_tty() {
        let tty = "/dev/ttys004";
        let ok = probe(
            vec![pane("%1", tty), pane("%2", "/dev/ttys005")],
            Some("%1"),
            false,
        );
        assert_eq!(
            destination(tty, &ok, true),
            Some(Dest::Tmux {
                socket: "/tmp/sock".into(),
                pane: "%1".into()
            })
        );
        // The own pane has another device: a different pane runs claude.
        let other = probe(
            vec![pane("%1", "/dev/ttys009"), pane("%2", tty)],
            Some("%1"),
            false,
        );
        assert_eq!(destination(tty, &other, true), None);
        // Two panes with that device.
        let two = probe(vec![pane("%1", tty), pane("%2", tty)], Some("%1"), false);
        assert_eq!(destination(tty, &two, true), None);
        // In tmux but the own pane is unknown: never fall through to iTerm.
        let lost = probe(vec![pane("%1", tty)], None, true);
        assert_eq!(destination(tty, &lost, true), None);
    }

    #[test]
    fn iterm_target_is_found_by_tty_only_outside_tmux() {
        let tty = "/dev/ttys004";
        let p = probe(vec![], None, true);
        assert_eq!(
            destination(tty, &p, false),
            Some(Dest::ITerm { tty: tty.into() })
        );
        assert_eq!(destination(tty, &probe(vec![], None, false), false), None);
    }
}
