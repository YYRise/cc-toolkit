//! Terminal text helpers. Widths are display columns: CJK characters take two.

use chrono::{DateTime, Local};
use std::time::SystemTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Cuts `s` to at most `max` columns, ending with `…` when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if width + w + 1 > max {
            break;
        }
        out.push(c);
        width += w;
    }
    out.push('…');
    out
}

/// Pads `s` with spaces on the right to `width` columns.
pub fn pad_right(s: &str, width: usize) -> String {
    let w = s.width();
    if w >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - w))
    }
}

/// Pads `s` with spaces on the left to `width` columns.
pub fn pad_left(s: &str, width: usize) -> String {
    let w = s.width();
    if w >= width {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(width - w))
    }
}

pub fn human_size(bytes: u64) -> String {
    const K: u64 = 1024;
    match bytes {
        b if b >= K * K * K => format!("{:.1}G", b as f64 / (K * K * K) as f64),
        b if b >= K * K => format!("{:.1}M", b as f64 / (K * K) as f64),
        b if b >= K => format!("{}K", b / K),
        b => format!("{b}B"),
    }
}

/// `MM-DD HH:MM` in local time.
pub fn short_time(t: SystemTime) -> String {
    DateTime::<Local>::from(t).format("%m-%d %H:%M").to_string()
}

/// Compact elapsed time: `45s`, `12m`, `2h13m`, `3d4h`.
pub fn human_duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h{}m", s / 3600, s % 3600 / 60),
        s => format!("{}d{}h", s / 86400, s % 86400 / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_by_columns() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("中文标题很长", 7), "中文标…");
        assert_eq!(truncate("中文标题很长", 7).width(), 7);
    }

    #[test]
    fn padding_by_columns() {
        assert_eq!(pad_right("中", 4), "中  ");
        assert_eq!(pad_left("ab", 4), "  ab");
        assert_eq!(pad_right("abcdef", 3), "abcdef");
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(45), "45s");
        assert_eq!(human_duration(750), "12m");
        assert_eq!(human_duration(2 * 3600 + 13 * 60 + 5), "2h13m");
        assert_eq!(human_duration(3 * 86400 + 4 * 3600), "3d4h");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(500), "500B");
        assert_eq!(human_size(2048), "2K");
        assert_eq!(human_size(3 * 1024 * 1024 / 2), "1.5M");
        assert_eq!(human_size(1024 * 1024 * 1024 + 600 * 1024 * 1024), "1.6G");
    }
}
