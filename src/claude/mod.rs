//! Access to Claude Code's local data (`~/.claude` by default).

pub mod delete;
pub mod jobs;
pub mod parse;
pub mod procs;
pub mod resume;
pub mod running;
pub mod session;
pub mod shells;

use std::path::PathBuf;

/// `$CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    home_dir().join(".claude")
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}
