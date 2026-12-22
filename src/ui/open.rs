//! Going to a session without resuming it in this terminal: switch to the tmux pane
//! or the tab it runs in, or open a new tab (a new window inside tmux). Used by the
//! finder (Enter on a running session, Ctrl-V) and by `cck sessions --open <id>`,
//! which Claude Code can run where the finder cannot.
//!
//! What to do is decided in `claude::terminal`; this module carries it out and says
//! what happened.

use super::Model;
use crate::claude::resume::{self, Launch, Place, copy_to_clipboard};
use crate::claude::running::live_registrations;
use crate::claude::same_dir;
use crate::claude::session::{Group, Session};
use crate::claude::terminal::{self, Opener, Probe, Route, Tab};
use crate::claude::{iterm, terminal_app, tmux, typein};
use crate::i18n::{Lang, lang};
use anyhow::{Result, anyhow, bail};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Where session `id` is right now (registrations are read fresh).
pub fn place_of(model: &Model, id: &str) -> Place {
    resume::place(id, &live_registrations(&model.config), terminal::tty_of)
}

/// How going to a running session turned out.
pub enum Reach {
    /// Its tmux pane or tab is in front now; the message says which.
    There(String),
    /// It runs in a tmux session no terminal shows: attach to it with this command.
    Attach(Launch),
    /// It cannot be reached; the message says why.
    Nowhere(String),
}

/// Goes to the running process `pid` on terminal `tty`.
pub fn reach(pid: i64, tty: Option<&str>) -> Result<Reach> {
    let route = terminal::route(pid, tty, &Probe::gather());
    let l = lang();
    Ok(match route {
        Route::Tmux {
            socket,
            pane,
            client,
            outer,
        } => {
            tmux::switch(&socket, client.as_deref(), &pane).map_err(|e| failed("tmux", e))?;
            let mut msg = l.switched_to(&l.tmux_pane(&pane.session_name, &pane.window_index));
            // The tab of the client that now shows it, when that is not cck's own.
            if let Some(tab) = outer
                && let Err(e) = focus(&tab)
            {
                msg = format!("{msg}\n{e:#}");
            }
            Reach::There(msg)
        }
        Route::Tab(tab) => {
            if focus(&tab)? {
                Reach::There(l.switched_to(tab_name(l, &tab)))
            } else {
                Reach::Nowhere(l.running_unreachable(pid, tty))
            }
        }
        Route::Attach { socket, pane } => {
            tmux::select(&socket, &pane).map_err(|e| failed("tmux", e))?;
            Reach::Attach(tmux_attach(&socket, &pane.session))
        }
        Route::Elsewhere { socket, pane } => {
            tmux::select(&socket, &pane).map_err(|e| failed("tmux", e))?;
            let cmd = tmux_attach(&socket, &pane.session).shell_command();
            Reach::Nowhere(l.tmux_elsewhere(&cmd, copy_to_clipboard(&cmd)))
        }
        Route::LostTmux => Reach::Nowhere(l.tmux_lost(pid, tty)),
        Route::Unreachable => Reach::Nowhere(l.running_unreachable(pid, tty)),
    })
}

/// Brings `tab` to the front. False when no tab of the app has that terminal.
fn focus(tab: &Tab) -> Result<bool> {
    match tab {
        Tab::ITerm(tty) => iterm::focus(tty).map_err(|e| failed("iTerm", e)),
        Tab::Terminal(tty) => terminal_app::focus(tty).map_err(|e| failed("Terminal", e)),
    }
}

fn tab_name(l: Lang, tab: &Tab) -> &'static str {
    match tab {
        Tab::ITerm(_) => l.iterm_tab(),
        Tab::Terminal(_) => l.terminal_tab(),
    }
}

fn failed(app: &str, e: anyhow::Error) -> anyhow::Error {
    anyhow!(lang().control_failed(app, &format!("{e:#}")))
}

fn tmux_attach(socket: &Path, session: &str) -> Launch {
    Launch {
        dir: None,
        argv: tmux::attach_argv(socket, session),
    }
}

/// What came of opening a new tab for a command.
pub enum Opened {
    /// A tab or tmux window runs it; the message says which.
    Tab(String),
    /// None could be opened: the message hands over the command.
    Copied(String),
}

impl Opened {
    fn message(self) -> String {
        match self {
            Opened::Tab(m) | Opened::Copied(m) => m,
        }
    }
}

/// Runs `launch` in a new tab next to cck: a tmux window inside tmux, an iTerm tab in
/// iTerm. Elsewhere the command is copied and shown instead.
pub fn new_tab(launch: &Launch) -> Result<Opened> {
    let l = lang();
    let cmd = launch.shell_command();
    Ok(match terminal::opener(&Probe::own_only()) {
        Opener::TmuxWindow { socket, session } => {
            let dir = match &launch.dir {
                Some(d) => d.clone(),
                None => std::env::current_dir()?,
            };
            // tmux builds the window's environment from its own and takes only
            // `PATH` from cck: pass on which Claude config cck reads.
            let env: Vec<(&str, OsString)> = std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|v| !v.is_empty())
                .map(|v| ("CLAUDE_CONFIG_DIR", v))
                .into_iter()
                .collect();
            let argv = with_program_path(&launch.argv);
            tmux::new_window(&socket, &session, &dir, &env, &argv)
                .map_err(|e| failed("tmux", e))?;
            Opened::Tab(l.opened_in(l.tmux_window(), &cmd))
        }
        Opener::ITermTab => {
            iterm::open_tab(&cmd).map_err(|e| failed("iTerm", e))?;
            Opened::Tab(l.opened_in(l.iterm_tab(), &cmd))
        }
        Opener::Clipboard => Opened::Copied(l.no_new_tab(&cmd, copy_to_clipboard(&cmd))),
    })
}

/// `argv` with its program found on this process's `PATH`: the window runs the
/// `claude` cck would run here, whatever its own shell does to `PATH`.
fn with_program_path(argv: &[OsString]) -> Vec<OsString> {
    let mut argv = argv.to_vec();
    if let Some(first) = argv.first_mut()
        && let Some(found) = find_program(first, std::env::var_os("PATH").as_deref())
    {
        *first = found.into_os_string();
    }
    argv
}

/// `program` as an absolute path: itself if it has a slash, else the first match on
/// `path` that is an executable file.
fn find_program(program: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let p = Path::new(program);
    if program.to_string_lossy().contains('/') {
        return std::path::absolute(p).ok();
    }
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(p))
        .find(|c| {
            c.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// What came of going to a session.
pub enum Went {
    /// Its tab is in front now (switched to, or newly opened).
    There,
    /// Nothing moved; tell the user why.
    Notice(String),
}

/// Opens session `s` in a new tab: switches to it if running, attaches if it runs in
/// the background, resumes it otherwise.
pub fn in_new_tab(model: &Model, s: &Session, group_cwd: Option<&str>) -> Result<Went> {
    let launch = match place_of(model, &s.id) {
        Place::Running { pid, tty } => match reach(pid, tty.as_deref())? {
            Reach::There(_) => return Ok(Went::There),
            Reach::Attach(launch) => launch,
            Reach::Nowhere(m) => return Ok(Went::Notice(m)),
        },
        Place::Background { job } => resume::attach_launch(&job),
        Place::Idle => resume::plan(s, group_cwd, false).launch(),
    };
    Ok(match new_tab(&launch)? {
        Opened::Tab(_) => Went::There,
        Opened::Copied(m) => Went::Notice(m),
    })
}

/// `cck sessions --open <id>`. `model` covers every project; `cwd` is the caller's
/// project directory. `new_tab`: open a session of `cwd` in a new tab as well, instead
/// of switching to it in place.
pub fn run(model: &Model, id: &str, cwd: &Path, new_tab_wanted: bool) -> Result<()> {
    let l = lang();
    let (s, g) = find(model, id)?;
    // Switching to the session that runs this very command would open the picker of
    // `/resume` and swallow what is typed after it.
    if in_claude_code() && is_current_session(&s.id, std::env::var("CLAUDE_CODE_SESSION_ID").ok()) {
        println!("{}", l.is_current_session(&s.id));
        return Ok(());
    }
    let msg = match place_of(model, &s.id) {
        Place::Running { pid, tty } => match reach(pid, tty.as_deref())? {
            Reach::There(m) => m,
            Reach::Attach(launch) => new_tab(&launch)?.message(),
            Reach::Nowhere(m) => bail!("{m}"),
        },
        Place::Background { job } => new_tab(&resume::attach_launch(&job))?.message(),
        Place::Idle => {
            let plan = resume::plan(s, g.cwd.as_deref(), false);
            // Claude Code's /resume switches in place, but only to sessions of its
            // own directory; for others a new tab is the only way in.
            let here = plan.dir.as_deref().is_some_and(|d| same_dir(d, cwd));
            if here && in_claude_code() && !new_tab_wanted {
                match typein::resume_in_place(&s.id) {
                    typein::Typed::Yes => l.typed_resume(&s.id),
                    typein::Typed::No => {
                        l.slash_resume(&s.id, copy_to_clipboard(&format!("/resume {}", s.id)))
                    }
                }
            } else {
                new_tab(&plan.launch())?.message()
            }
        }
    };
    println!("{msg}");
    Ok(())
}

/// `cck sessions --rename <id> <name>`: gives the session (an ID prefix is enough) a
/// new title and says so.
pub fn rename(model: &Model, id: &str, name: &str) -> Result<()> {
    let (s, _) = find(model, id)?;
    let title = crate::claude::rename::rename(&model.config, s, name)?;
    println!("{}", lang().renamed(&s.id, &title));
    Ok(())
}

/// `cck sessions --renew [ID...]`: restarts the cleanup clock of the sessions named by
/// `ids` (prefixes are enough), or of every session on screen when `ids` is empty
/// (the model was loaded with the filters). One line per session, then the total.
/// Fails, after trying them all, if any could not be renewed.
pub fn renew(model: &Model, ids: &[String]) -> Result<()> {
    let l = lang();
    let mut sessions: Vec<&Session> = Vec::new();
    if ids.is_empty() {
        sessions.extend(model.groups.iter().flat_map(|g| &g.sessions));
        if sessions.is_empty() {
            eprintln!("{}", l.no_sessions_match());
            std::process::exit(1);
        }
    } else {
        // Resolve every ID first: a typo renews nothing.
        for id in ids {
            let (s, _) = find(model, id)?;
            if !sessions.iter().any(|x| x.id == s.id) {
                sessions.push(s);
            }
        }
    }
    let mut done = 0;
    let mut failed = 0;
    for s in sessions {
        let short = &s.id[..8.min(s.id.len())];
        match crate::claude::renew::renew(&model.config, s) {
            Ok(()) => {
                done += 1;
                println!("  {short}  {}", super::display_title(s));
            }
            Err(e) => {
                failed += 1;
                eprintln!("  {short}  {e:#}");
            }
        }
    }
    println!("{}", l.renewed_count(done));
    if failed > 0 {
        bail!("{}", l.renew_failed_count(failed));
    }
    Ok(())
}

/// True if `id` is the session Claude Code reports as its own (`own`).
fn is_current_session(id: &str, own: Option<String>) -> bool {
    own.is_some_and(|o| !o.trim().is_empty() && o.trim().eq_ignore_ascii_case(id))
}

/// True inside a Claude Code session (it sets `CLAUDECODE=1` for its commands).
fn in_claude_code() -> bool {
    std::env::var_os("CLAUDECODE").is_some_and(|v| v == "1")
}

/// The session whose ID is `id`, or the only one starting with it.
pub fn find<'a>(model: &'a Model, id: &str) -> Result<(&'a Session, &'a Group)> {
    let l = lang();
    let id = id.trim();
    if let Some(found) = model.find(id) {
        return Ok(found);
    }
    let matches: Vec<_> = model
        .groups
        .iter()
        .flat_map(|g| g.sessions.iter().map(move |s| (s, g)))
        .filter(|(s, _)| id.len() >= 4 && s.id.starts_with(id))
        .collect();
    match matches.as_slice() {
        [one] => Ok(*one),
        [] => bail!("{}", l.open_not_found(id)),
        many => bail!("{}", l.open_ambiguous(id, many.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn iterm_messages_read_as_before() {
        let iterm = Tab::ITerm(String::new());
        let l = Lang::Zh;
        assert_eq!(
            l.switched_to(tab_name(l, &iterm)),
            "会话正在运行，已切换到它所在的 iTerm 标签"
        );
        assert_eq!(
            l.opened_in(l.iterm_tab(), "x"),
            "已在新的 iTerm 标签中运行：x"
        );
        let l = Lang::En;
        assert_eq!(
            l.switched_to(tab_name(l, &iterm)),
            "The session is running; switched to its iTerm tab"
        );
        assert_eq!(
            l.opened_in(l.iterm_tab(), "x"),
            "Running in a new iTerm tab: x"
        );
    }

    #[test]
    fn recognises_the_current_session() {
        let id = "0123abcd-0000-4000-8000-00000000beef";
        assert!(is_current_session(id, Some(id.to_string())));
        assert!(is_current_session(
            id,
            Some(format!(" {}\n", id.to_uppercase()))
        ));
        assert!(!is_current_session(id, None));
        assert!(!is_current_session(id, Some(String::new())));
        assert!(!is_current_session(id, Some("other".into())));
    }

    #[test]
    fn finds_programs_on_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("claude");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("claude"), "not executable").unwrap();
        let path = std::env::join_paths([other.path(), dir.path()]).unwrap();

        // Not executable yet: nothing found.
        assert_eq!(find_program("claude".as_ref(), Some(&path)), None);
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_program("claude".as_ref(), Some(&path)), Some(bin));
        assert_eq!(find_program("claude".as_ref(), None), None);
        // A relative directory on PATH is skipped, as it would depend on the cwd.
        assert_eq!(find_program("claude".as_ref(), Some("bin".as_ref())), None);
        // A path is kept, made absolute.
        assert_eq!(
            find_program("/opt/claude".as_ref(), Some(&path)),
            Some(PathBuf::from("/opt/claude"))
        );
        assert!(
            find_program("./claude".as_ref(), None)
                .unwrap()
                .is_absolute()
        );
    }
}
