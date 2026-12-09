//! Terminal text helpers. Widths are display columns: CJK characters take two.
//! Text is cut to fit by `char_width`, padded by what the terminal draws.

use chrono::{DateTime, Local};
use std::time::SystemTime;
use unicode_display_width::is_double_width;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Columns `c` may take: the more of what the terminal draws and of skim's count,
/// which is two for U+FE0F and double-width characters and one for any other,
/// zero-width ones too. skim cuts off the end of a row it counts wider than the
/// list, so text that fits by this count keeps its end in skim as well.
pub fn char_width(c: char) -> usize {
    let skim = if c == '\u{FE0F}' || is_double_width(c) {
        2
    } else {
        1
    };
    skim.max(c.width().unwrap_or(0))
}

/// Columns `s` may take, by `char_width`.
pub fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Cuts `s` to at most `max` columns by `char_width`, ending with `…` when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if str_width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for c in s.chars() {
        let w = char_width(c);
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
    fn widths_are_the_most_either_count_gives() {
        // skim's count, larger: U+FE0F is two, a zero-width char one.
        assert_eq!(str_width("⚠\u{FE0F}"), 3);
        assert_eq!(str_width("e\u{301}"), 2);
        assert_eq!(str_width("👨\u{200d}👩"), 5);
        // Both agree.
        assert_eq!(str_width("表格 ok"), 7);
    }

    #[test]
    fn truncate_cuts_only_when_it_must() {
        // Six columns by skim's count, four on screen, two by unicode-width per char:
        // it used to keep every char and still add the ellipsis.
        let warn = "⚠\u{FE0F}⚠\u{FE0F}";
        assert_eq!(truncate(warn, 6), warn);
        assert_eq!(truncate(warn, 3), "⚠…");
        for s in [
            "",
            "abc",
            warn,
            "café",
            "e\u{301}e\u{301}e\u{301}",
            "👨\u{200d}👩\u{200d}👧 family",
            "表格改成服务端分页",
            "mixed 表格 ⚠\u{FE0F} e\u{301} end",
        ] {
            for max in 1..=16 {
                let out = truncate(s, max);
                assert!(str_width(&out) <= max, "{s:?} {max}: {out:?}");
                if out != s {
                    let kept = out.strip_suffix('…').unwrap();
                    assert!(s.starts_with(kept) && kept.len() < s.len(), "{s:?} {max}");
                }
            }
        }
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
