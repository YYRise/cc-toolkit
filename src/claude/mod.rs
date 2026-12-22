//! Access to Claude Code's local data (`~/.claude` by default).

pub mod delete;
pub mod history;
pub mod iterm;
pub mod jobs;
pub mod parse;
pub mod procs;
pub mod rename;
pub mod renew;
pub mod resume;
pub mod running;
pub mod session;
pub mod shells;
pub mod terminal;
pub mod terminal_app;
pub mod tmux;
pub mod typein;

use std::path::{Path, PathBuf};

/// `$CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    home_dir().join(".claude")
}

/// Claude Code deletes sessions idle for longer than this many days
/// (`cleanupPeriodDays` in `settings.json`, default 30). Only the user settings file is
/// read, so a value set by a project or by policy is not seen.
pub fn cleanup_period_days(config_dir: &Path) -> u64 {
    std::fs::read(config_dir.join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("cleanupPeriodDays")?.as_u64())
        .filter(|&d| d >= 1)
        .unwrap_or(30)
}

/// True if `a` and `b` are the same existing directory (symlinks resolved).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cleanup_period() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(cleanup_period_days(dir.path()), 30);
        let settings = dir.path().join("settings.json");
        std::fs::write(&settings, r#"{"cleanupPeriodDays": 3650}"#).unwrap();
        assert_eq!(cleanup_period_days(dir.path()), 3650);
        std::fs::write(&settings, r#"{"cleanupPeriodDays": 0}"#).unwrap();
        assert_eq!(cleanup_period_days(dir.path()), 30);
        std::fs::write(&settings, "{").unwrap();
        assert_eq!(cleanup_period_days(dir.path()), 30);
    }
}
