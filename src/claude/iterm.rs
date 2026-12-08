//! Driving iTerm2 through AppleScript: find the tab a terminal belongs to, open tabs.
//!
//! Values reach the scripts as `argv` of their `run` handler and are never spliced
//! into the script text, so a directory name or a command cannot change what a
//! script does.

use anyhow::{Result, bail};
use std::process::{Command, Stdio};

/// True when running inside iTerm2 on macOS. Inside tmux `TERM_PROGRAM` is `tmux`:
/// tabs could not be matched by terminal there, so that counts as "not iTerm".
pub fn available() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("TERM_PROGRAM").is_some_and(|v| v == "iTerm.app")
}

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
fn tty_path(name: &str) -> Option<String> {
    let rest = name
        .strip_prefix("tty")
        .or_else(|| name.strip_prefix("pts/"))?;
    let ok = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| format!("/dev/{name}"))
}

const FOCUS: &[&str] = &[
    "on run argv",
    "  set target to item 1 of argv",
    "  tell application \"iTerm2\"",
    "    repeat with w in windows",
    "      repeat with t in tabs of w",
    "        repeat with s in sessions of t",
    "          if tty of s is target then",
    "            tell w to select",
    "            tell t to select",
    "            tell s to select",
    "            activate",
    "            return \"found\"",
    "          end if",
    "        end repeat",
    "      end repeat",
    "    end repeat",
    "  end tell",
    "  return \"none\"",
    "end run",
];

const OPEN_TAB: &[&str] = &[
    "on run argv",
    "  tell application \"iTerm2\"",
    "    if (count of windows) is 0 then",
    "      set w to (create window with default profile)",
    "    else",
    "      set w to current window",
    "      tell w to create tab with default profile",
    "    end if",
    // Typed into the tab's shell, so the user's PATH applies and the tab stays
    // open after `claude` exits.
    "    tell current session of w to write text (item 1 of argv)",
    "    activate",
    "  end tell",
    "end run",
];

/// Brings the iTerm tab whose terminal is `tty` to the front. False if no tab has it.
pub fn focus(tty: &str) -> Result<bool> {
    Ok(osascript(FOCUS, tty)?.trim() == "found")
}

/// Opens a new tab in the current iTerm window (or a new window) and runs `command`
/// in its shell. `command` must already be quoted for the shell.
pub fn open_tab(command: &str) -> Result<()> {
    osascript(OPEN_TAB, command).map(drop)
}

fn osascript(script: &[&str], arg: &str) -> Result<String> {
    let mut cmd = Command::new("osascript");
    for line in script {
        cmd.arg("-e").arg(line);
    }
    let out = cmd.arg(arg).stdin(Stdio::null()).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_names() {
        assert_eq!(tty_path("ttys004").as_deref(), Some("/dev/ttys004"));
        assert_eq!(tty_path("pts/3").as_deref(), Some("/dev/pts/3"));
        assert_eq!(tty_path("??"), None);
        assert_eq!(tty_path(""), None);
        assert_eq!(tty_path("tty"), None);
        assert_eq!(tty_path("ttys0/../x"), None);
        assert_eq!(tty_path("pts/3 x"), None);
    }
}
