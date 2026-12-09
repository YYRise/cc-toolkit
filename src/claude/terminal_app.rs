//! Driving macOS Terminal through AppleScript: bring forward the tab a terminal
//! belongs to. Terminal has no scripting command for opening a tab, so new tabs are
//! not offered there.
//!
//! As with iTerm2, the terminal device reaches the script as `argv` of its `run`
//! handler, and the script first checks that Terminal runs.

use super::terminal::osascript;
use anyhow::Result;

const FOCUS: &[&str] = &[
    "on run argv",
    "  set target to item 1 of argv",
    "  if application \"Terminal\" is not running then return \"none\"",
    "  tell application \"Terminal\"",
    "    repeat with w in windows",
    "      repeat with t in tabs of w",
    "        if tty of t is target then",
    "          set selected tab of w to t",
    "          set index of w to 1",
    "          activate",
    "          return \"found\"",
    "        end if",
    "      end repeat",
    "    end repeat",
    "  end tell",
    "  return \"none\"",
    "end run",
];

/// Brings the Terminal tab whose terminal is `tty` to the front. False if no tab has
/// it or Terminal does not run.
pub fn focus(tty: &str) -> Result<bool> {
    Ok(osascript(FOCUS, tty)?.trim() == "found")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_checks_that_terminal_runs_before_telling_it() {
        let check = FOCUS.iter().position(|l| l.contains("is not running"));
        let tell = FOCUS.iter().position(|l| l.contains("tell application"));
        assert!(check.unwrap() < tell.unwrap());
        assert!(FOCUS.iter().any(|l| l.contains("item 1 of argv")));
    }
}
