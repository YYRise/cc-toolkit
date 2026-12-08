//! Going to a session without resuming it in this terminal: switch to the iTerm tab
//! it runs in, or open a new tab. Used by the finder (Enter on a running session,
//! Ctrl-V) and by `cck sessions --open <id>`, which Claude Code can run where the
//! finder cannot.

use super::Model;
use crate::claude::iterm;
use crate::claude::resume::{self, Place, copy_to_clipboard};
use crate::claude::running::live_registrations;
use crate::claude::same_dir;
use crate::claude::session::{Group, Session};
use crate::i18n::lang;
use anyhow::{Result, anyhow, bail};
use std::path::Path;

/// Where session `id` is right now (registrations are read fresh).
pub fn place_of(model: &Model, id: &str) -> Place {
    resume::place(id, &live_registrations(&model.config), iterm::tty_of)
}

/// Switches to the iTerm tab on terminal `tty`. False outside iTerm or when no tab
/// has it.
pub fn focus(tty: Option<&str>) -> Result<bool> {
    match tty {
        Some(t) if iterm::available() => {
            iterm::focus(t).map_err(|e| anyhow!(lang().iterm_failed(&format!("{e:#}"))))
        }
        _ => Ok(false),
    }
}

/// Runs shell command `cmd` in a new iTerm tab; outside iTerm, copies it instead.
/// Returns the message to show.
pub fn new_tab(cmd: &str) -> Result<String> {
    let l = lang();
    if iterm::available() {
        iterm::open_tab(cmd).map_err(|e| anyhow!(l.iterm_failed(&format!("{e:#}"))))?;
        Ok(l.opened_tab(cmd))
    } else {
        Ok(l.no_iterm(cmd, copy_to_clipboard(cmd)))
    }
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
    let l = lang();
    let cmd = match place_of(model, &s.id) {
        Place::Running { pid, tty } => {
            return Ok(if focus(tty.as_deref())? {
                Went::There
            } else {
                Went::Notice(l.running_unreachable(pid, tty.as_deref()))
            });
        }
        Place::Background { job } => resume::attach_command(&job),
        Place::Idle => resume::plan(s, group_cwd, false).shell_command(),
    };
    Ok(if iterm::available() {
        new_tab(&cmd)?;
        Went::There
    } else {
        Went::Notice(new_tab(&cmd)?)
    })
}

/// `cck sessions --open <id>`. `model` covers every project; `cwd` is the caller's
/// project directory.
pub fn run(model: &Model, id: &str, cwd: &Path) -> Result<()> {
    let l = lang();
    let (s, g) = find(model, id)?;
    let msg = match place_of(model, &s.id) {
        Place::Running { pid, tty } => {
            if !focus(tty.as_deref())? {
                bail!("{}", l.running_unreachable(pid, tty.as_deref()));
            }
            l.switched_to_tab().to_string()
        }
        Place::Background { job } => new_tab(&resume::attach_command(&job))?,
        Place::Idle => {
            let plan = resume::plan(s, g.cwd.as_deref(), false);
            // Claude Code's /resume switches in place, but only to sessions of its
            // own directory; for others a new tab is the only way in.
            let here = plan.dir.as_deref().is_some_and(|d| same_dir(d, cwd));
            if here && in_claude_code() {
                l.slash_resume(&s.id)
            } else {
                new_tab(&plan.shell_command())?
            }
        }
    };
    println!("{msg}");
    Ok(())
}

/// True inside a Claude Code session (it sets `CLAUDECODE=1` for its commands).
fn in_claude_code() -> bool {
    std::env::var_os("CLAUDECODE").is_some_and(|v| v == "1")
}

/// The session whose ID is `id`, or the only one starting with it.
fn find<'a>(model: &'a Model, id: &str) -> Result<(&'a Session, &'a Group)> {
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
