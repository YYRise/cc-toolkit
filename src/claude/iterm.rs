//! Driving iTerm2 through AppleScript: find the tab a terminal belongs to, open tabs.
//!
//! Values reach the scripts as `argv` of their `run` handler and are never spliced
//! into the script text, so a directory name or a command cannot change what a
//! script does. Each script first checks that iTerm2 runs: telling an app that does
//! not would start it.

use super::terminal::osascript;
use anyhow::Result;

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
        for script in [FOCUS, OPEN_TAB] {
            let check = script.iter().position(|l| l.contains("is not running"));
            let tell = script.iter().position(|l| l.contains("tell application"));
            assert!(check.unwrap() < tell.unwrap());
            // Values come from argv only.
            assert!(script.iter().any(|l| l.contains("item 1 of argv")));
        }
    }
}
