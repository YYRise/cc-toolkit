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

/// Breaks the lines of `text` so that none is wider than `width` columns by
/// `char_width`, at the last space where there is one, else between characters.
/// SGR color sequences (`ESC [ ... m`) take no columns, and a broken line's colors
/// start the next one again. A rule (a line of `─` only) is cut to `width` instead.
///
/// For skim's preview pane: its wrapping (ratatui's) can put a double-width character
/// in the pane's last column, one column past it. With the pane at the right edge,
/// the terminal moves it to the start of the next row, the list's cursor column,
/// which skim does not redraw. Lines that already fit are left as they are.
pub fn wrap_ansi(text: &str, width: usize) -> String {
    if width == 0 {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        wrap_line(line, width, &mut out);
    }
    out
}

/// A piece of a line: an escape sequence, or a character and its columns.
enum Piece<'a> {
    Esc(&'a str),
    Char(char, usize),
}

fn pieces(line: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '\x1b' {
            // Up to and including the final byte of a CSI sequence (`m` for colors).
            let end = rest[1..]
                .char_indices()
                .find(|&(i, c)| i > 0 && ('@'..='~').contains(&c))
                .map_or(rest.len(), |(i, c)| 1 + i + c.len_utf8());
            out.push(Piece::Esc(&rest[..end]));
            rest = &rest[end..];
        } else {
            out.push(Piece::Char(c, char_width(c)));
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut String) {
    let pieces = pieces(line);
    let chars = || {
        pieces.iter().filter_map(|p| match p {
            Piece::Char(c, w) => Some((*c, *w)),
            Piece::Esc(_) => None,
        })
    };
    if chars().map(|(_, w)| w).sum::<usize>() <= width {
        out.push_str(line);
        return;
    }
    let rule = chars().all(|(c, _)| c == '─');
    let colored = pieces.iter().any(|p| matches!(p, Piece::Esc(_)));
    // Colors in force: what was set since the last reset.
    let mut active: Vec<&str> = Vec::new();
    // The row being built, its columns, and where it may break: just after its last
    // space, with the colors in force there.
    let mut row: Vec<&Piece> = Vec::new();
    let mut cols = 0;
    let mut space: Option<(usize, Vec<&str>)> = None;
    for p in &pieces {
        match p {
            Piece::Esc(seq) => {
                if *seq == "\x1b[0m" || *seq == "\x1b[m" {
                    active.clear();
                } else if seq.ends_with('m') {
                    active.push(seq);
                }
                row.push(p);
            }
            Piece::Char(c, w) => {
                if rule && cols + w > width {
                    break;
                }
                // Break before this character, at the last space if the row has one
                // with something after it, until the character fits.
                while cols > 0 && cols + w > width {
                    let (keep, carry) = match space.take() {
                        Some((at, colors)) if at < row.len() => (at, colors),
                        _ => (row.len(), active.clone()),
                    };
                    let rest: Vec<&Piece> = row.split_off(keep);
                    push_pieces(&row, out);
                    if colored {
                        out.push_str("\x1b[0m");
                    }
                    out.push('\n');
                    out.extend(carry.iter().copied());
                    row = rest;
                    cols = row
                        .iter()
                        .map(|p| match p {
                            Piece::Char(_, w) => *w,
                            Piece::Esc(_) => 0,
                        })
                        .sum();
                }
                row.push(p);
                cols += w;
                if c.is_whitespace() {
                    space = Some((row.len(), active.clone()));
                }
            }
        }
    }
    push_pieces(&row, out);
}

fn push_pieces(row: &[&Piece], out: &mut String) {
    for p in row {
        match p {
            Piece::Esc(seq) => out.push_str(seq),
            Piece::Char(c, _) => out.push(*c),
        }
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

    /// Visible text of each line: escapes dropped.
    fn visible(s: &str) -> Vec<String> {
        s.split('\n')
            .map(|l| {
                pieces(l)
                    .iter()
                    .filter_map(|p| match p {
                        Piece::Char(c, _) => Some(*c),
                        Piece::Esc(_) => None,
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn wrap_leaves_lines_that_fit() {
        let text = "ID    6513270e\n\x1b[2m修改\x1b[0m  12-07";
        assert_eq!(wrap_ansi(text, 20), text);
        assert_eq!(wrap_ansi("anything", 0), "anything");
    }

    #[test]
    fn wrap_breaks_at_the_last_space() {
        assert_eq!(wrap_ansi("one two three", 9), "one two \nthree");
        // No space: between characters, a wide one never split.
        assert_eq!(wrap_ansi("接口加返回", 5), "接口\n加返\n回");
        // The case skim's preview got wrong: 38 columns, then a wide character, in 39.
        let line = "[assistant] 接口加 page、page_size，返回 total";
        for row in visible(&wrap_ansi(line, 39)) {
            assert!(str_width(&row) <= 39, "{row}");
        }
    }

    #[test]
    fn wrap_carries_colors_to_the_next_row() {
        let out = wrap_ansi("\x1b[2mab cd\x1b[0m", 3);
        assert_eq!(out, "\x1b[2mab \x1b[0m\n\x1b[2mcd\x1b[0m");
        // Plain text gets no escapes.
        assert_eq!(wrap_ansi("ab cd", 3), "ab \ncd");
    }

    #[test]
    fn wrap_cuts_a_rule() {
        let rule = format!("\x1b[2m{}\x1b[0m", "─".repeat(40));
        assert_eq!(visible(&wrap_ansi(&rule, 39)), vec!["─".repeat(39)]);
    }

    /// Whatever the text, no row is wider than the pane, no character is lost, and
    /// ratatui's wrapping (skim's preview) has nothing left to break: no double-width
    /// character ends up in the last column.
    #[test]
    fn wrapped_text_fits_ratatui_wrapping() {
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;
        use ratatui::widgets::{Paragraph, Widget, Wrap};
        let parts = [
            "a", "bc", " ", "接", "、", "，", "回", "x", "\x1b[31m", "\x1b[0m", "  ",
        ];
        let mut seed: u64 = 7;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for width in 3..48usize {
            for _ in 0..60 {
                let n = next() % 60;
                let text: String = (0..n).map(|_| parts[next() % parts.len()]).collect();
                let out = wrap_ansi(&text, width);
                let rows = visible(&out);
                assert_eq!(rows.concat(), visible(&text).concat(), "{text:?}");
                for row in &rows {
                    assert!(str_width(row) <= width, "{width} {text:?} -> {row:?}");
                }
                let area = Rect::new(0, 0, width as u16, rows.len() as u16 + 2);
                let mut buf = Buffer::empty(area);
                Paragraph::new(rows.join("\n"))
                    .wrap(Wrap { trim: false })
                    .render(area, &mut buf);
                for y in 0..area.height {
                    let last = buf[(area.width - 1, y)].symbol();
                    assert!(
                        str_width(last) <= 1,
                        "{width} {text:?}: {last:?} in the last column"
                    );
                }
                // Nothing re-wrapped: the row after the last one is empty.
                let after: String = (0..area.width)
                    .map(|x| buf[(x, rows.len() as u16)].symbol().to_string())
                    .collect();
                assert!(after.trim().is_empty(), "{width} {text:?}");
            }
        }
    }
}
