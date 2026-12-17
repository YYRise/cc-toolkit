//! Driving iTerm2 through AppleScript: find the tab a terminal belongs to, open tabs.
//!
//! Values reach the scripts as `argv` of their `run` handler and are never spliced
//! into the script text, so a directory name or a command cannot change what a
//! script does. Each script first checks that iTerm2 runs: telling an app that does
//! not would start it.

use super::terminal::{osascript, osascript_command};
use anyhow::Result;
use std::process::Stdio;

/// True when cck itself runs in iTerm2 on macOS. Inside tmux `TERM_PROGRAM` is
/// `tmux`: new tabs then open as tmux windows instead.
pub fn inside() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("TERM_PROGRAM").is_some_and(|v| v == "iTerm.app")
}

const FOCUS: &[&str] = &[
    "on run argv",
    "  set target to item 1 of argv",
    "  if application \"iTerm2\" is not running then return \"none\"",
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
    "  if application \"iTerm2\" is not running then error \"iTerm2 is not running\"",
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

/// What the one session on terminal `argv 1` shows, after `ok` and a newline; `none`
/// if there is no such session, several, or iTerm2 does not run.
const CONTENTS: &[&str] = &[
    "on run argv",
    "  set target to item 1 of argv",
    "  if application \"iTerm2\" is not running then return \"none\"",
    "  set hits to 0",
    "  set shown to \"\"",
    "  tell application \"iTerm2\"",
    "    repeat with w in windows",
    "      repeat with t in tabs of w",
    "        repeat with s in sessions of t",
    "          if tty of s is target then",
    "            set hits to hits + 1",
    "            set shown to contents of s",
    "          end if",
    "        end repeat",
    "      end repeat",
    "    end repeat",
    "  end tell",
    "  if hits is not 1 then return \"none\"",
    "  return \"ok\" & linefeed & shown",
    "end run",
];

/// Types `argv 2`, then Enter, into the one session on terminal `argv 1`; does
/// nothing unless exactly one session has it. The text goes in without a newline
/// and Enter (character 13) separately: a long text written with its newline is not
/// submitted. `System Events` is not used.
const TYPE: &[&str] = &[
    "on run argv",
    "  set target to item 1 of argv",
    "  set typed to item 2 of argv",
    "  if application \"iTerm2\" is not running then return \"none\"",
    "  set hits to 0",
    "  tell application \"iTerm2\"",
    "    repeat with w in windows",
    "      repeat with t in tabs of w",
    "        repeat with s in sessions of t",
    "          if tty of s is target then set hits to hits + 1",
    "        end repeat",
    "      end repeat",
    "    end repeat",
    "    if hits is not 1 then return \"none\"",
    "    repeat with w in windows",
    "      repeat with t in tabs of w",
    "        repeat with s in sessions of t",
    "          if tty of s is target then",
    "            tell s to write text typed newline NO",
    "            delay 0.3",
    "            tell s to write text (ASCII character 13) newline NO",
    "            return \"typed\"",
    "          end if",
    "        end repeat",
    "      end repeat",
    "    end repeat",
    "  end tell",
    "  return \"none\"",
    "end run",
];

/// The text on the screen of the session on terminal `tty`; `None` if there is not
/// exactly one such session.
pub fn contents(tty: &str) -> Result<Option<String>> {
    let out = osascript(CONTENTS, tty)?;
    Ok(out
        .strip_prefix("ok\n")
        .map(|s| s.replace("\r\n", "\n").replace('\r', "\n")))
}

/// Types `text` and Enter into the session on terminal `tty`. False if there is not
/// exactly one such session.
pub fn type_line(tty: &str, text: &str) -> Result<bool> {
    let mut cmd = osascript_command(TYPE, tty);
    cmd.arg(text);
    let out = cmd.stdin(Stdio::null()).output()?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim() == "typed")
}

/// Brings the iTerm tab whose terminal is `tty` to the front. False if no tab has it
/// or iTerm2 does not run.
pub fn focus(tty: &str) -> Result<bool> {
    Ok(osascript(FOCUS, tty)?.trim() == "found")
}

/// Opens a new tab in the current iTerm window (or a new window) and runs `command`
/// in its shell. `command` must already be quoted for the shell.
pub fn open_tab(command: &str) -> Result<()> {
    osascript(OPEN_TAB, command).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_check_that_iterm_runs_before_telling_it() {
        for script in [FOCUS, OPEN_TAB, CONTENTS, TYPE] {
            let check = script.iter().position(|l| l.contains("is not running"));
            let tell = script.iter().position(|l| l.contains("tell application"));
            assert!(check.unwrap() < tell.unwrap());
            // Values come from argv only.
            assert!(script.iter().any(|l| l.contains("item 1 of argv")));
        }
        // Typing never goes through System Events, and only after counting matches.
        assert!(!TYPE.iter().any(|l| l.contains("System Events")));
        let count = TYPE
            .iter()
            .position(|l| l.contains("hits is not 1"))
            .unwrap();
        let write = TYPE.iter().position(|l| l.contains("write text")).unwrap();
        assert!(count < write);
    }
}
