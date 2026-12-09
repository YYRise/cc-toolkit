//! Numbered menu UI: pages of sessions, pick by number or range, `/word` to filter.
//! Works in any terminal, including ones where a full-screen UI is unwanted.

use super::{
    Model, Outcome, column_header, confirm_and_delete, project_label, prompt, session_columns,
};
use crate::claude::session::Session;
use crate::i18n::lang;
use anyhow::Result;

const PAGE_SIZE: usize = 20;

pub fn run(model: &mut Model) -> Result<()> {
    let l = lang();
    let mut filter = String::new();
    let mut page = 0usize;
    loop {
        if model.total() == 0 {
            println!("{}", l.no_sessions_left());
            return Ok(());
        }
        // (group index, session) pairs that pass the filter, in display order.
        let view: Vec<(usize, &Session)> = model
            .groups
            .iter()
            .enumerate()
            .flat_map(|(gi, g)| g.sessions.iter().map(move |s| (gi, s)))
            .filter(|(gi, s)| matches_filter(model, *gi, s, &filter))
            .collect();
        let pages = view.len().div_ceil(PAGE_SIZE).max(1);
        page = page.min(pages - 1);
        render(model, &view, page, pages, &filter);

        let Some(input) = prompt("> ")? else {
            return Ok(());
        };
        let input = input.trim();
        match input {
            "" => {}
            "q" | "Q" | "quit" | "exit" => return Ok(()),
            "n" | "N" => {
                if page + 1 < pages {
                    page += 1
                } else {
                    println!("{}", l.last_page())
                }
            }
            "p" | "P" => {
                if page > 0 {
                    page -= 1
                } else {
                    println!("{}", l.first_page())
                }
            }
            _ if input.starts_with('/') => {
                filter = input[1..].trim().to_string();
                page = 0;
            }
            _ => match parse_selection(input, view.len()) {
                Err(msg) => eprintln!("{msg}"),
                Ok(numbers) => {
                    let picked: Vec<&Session> = numbers.iter().map(|&n| view[n - 1].1).collect();
                    let outcome = confirm_and_delete(model, &picked, &[])?;
                    if !after_delete(model, outcome)? {
                        return Ok(());
                    }
                }
            },
        }
    }
}

/// After a delete prompt: loads the list again whatever came of it, as the finder
/// does. With nothing deleted it may still be out of date: a picked session is kept
/// if it changed since it was listed or started running, and listed as it was, it
/// would be kept again on every try. `false` to stop.
fn after_delete(model: &mut Model, outcome: Outcome) -> Result<bool> {
    if matches!(outcome, Outcome::Quit) {
        return Ok(false);
    }
    model.reload()?;
    Ok(true)
}

fn matches_filter(model: &Model, group: usize, s: &Session, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let g = &model.groups[group];
    let haystack = format!(
        "{} {} {} {}",
        s.title,
        s.id,
        project_label(g),
        g.project_dir
    )
    .to_lowercase();
    haystack.contains(&filter.to_lowercase())
}

fn render(model: &Model, view: &[(usize, &Session)], page: usize, pages: usize, filter: &str) {
    let l = lang();
    // The menu only runs on a terminal; NO_COLOR still applies.
    let color = super::no_color_unset();
    println!();
    let mut head = model.summary_line();
    if !filter.is_empty() {
        head += &format!("   {}", l.filter_label(filter, view.len()));
    }
    println!("{head}");
    println!();
    println!("  {:>3}  {}", "#", column_header());
    if view.is_empty() {
        println!("  {}", l.no_matches());
    }
    let start = page * PAGE_SIZE;
    let mut prev_group = None;
    for (offset, (gi, s)) in view.iter().enumerate().skip(start).take(PAGE_SIZE) {
        if model.all && prev_group != Some(*gi) {
            let g = &model.groups[*gi];
            println!(
                "  \x1b[1m{}\x1b[0m",
                l.group_header(&project_label(g), g.sessions.len())
            );
            prev_group = Some(*gi);
        }
        println!(
            "  {:>3}  {}",
            offset + 1,
            session_columns(model, s, 56, color)
        );
    }
    println!();
    println!("{}{}", l.page(page + 1, pages), l.menu_select_hint());
    println!("{}", l.menu_keys());
}

/// Parses `3 5 10-12` (commas also work) into sorted, de-duplicated 1-based numbers.
pub fn parse_selection(input: &str, max: usize) -> Result<Vec<usize>, String> {
    let l = lang();
    let mut picked = Vec::new();
    for token in input.split([' ', ',', '，']).filter(|t| !t.is_empty()) {
        let (a, b) = match token.split_once('-') {
            Some((a, b)) => (a.parse::<usize>(), b.parse::<usize>()),
            None => (token.parse::<usize>(), token.parse::<usize>()),
        };
        let (Ok(a), Ok(b)) = (a, b) else {
            return Err(l.bad_token(token));
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        if lo < 1 || hi > max {
            return Err(l.out_of_range(token, max));
        }
        picked.extend(lo..=hi);
    }
    picked.sort_unstable();
    picked.dedup();
    if picked.is_empty() {
        return Err(l.bad_token(input));
    }
    Ok(picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_parsing() {
        assert_eq!(parse_selection("3 5 7", 10), Ok(vec![3, 5, 7]));
        assert_eq!(parse_selection("10-12,2", 20), Ok(vec![2, 10, 11, 12]));
        assert_eq!(parse_selection("5-3 4", 10), Ok(vec![3, 4, 5]));
        assert_eq!(parse_selection("1，2", 10), Ok(vec![1, 2]));
        assert!(parse_selection("0", 10).is_err());
        assert!(parse_selection("11", 10).is_err());
        assert!(parse_selection("1-99", 10).is_err());
        assert!(parse_selection("abc", 10).is_err());
        assert!(parse_selection("-3", 10).is_err());
        assert!(parse_selection(" ", 10).is_err());
    }

    /// A session written to after the menu listed it is kept when deleted; the list is
    /// loaded again all the same, so picked again, it goes.
    #[test]
    fn the_list_is_loaded_again_after_every_delete_prompt() {
        use super::super::confirm_and_delete_with;
        use super::super::leftovers::tests::{S, config, model};
        use std::io::Write;
        let dir = config();
        let mut m = model(dir.path(), false);
        let path = m.find(S).unwrap().0.path.clone();
        let mut transcript = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(transcript, "{{}}").unwrap();
        let yes = |_: &str| Ok::<_, anyhow::Error>(Some("y".to_string()));

        let out = confirm_and_delete_with(&m, &[m.find(S).unwrap().0], &[], yes).unwrap();
        assert!(matches!(out, Outcome::Unchanged));
        assert!(path.exists());
        assert!(after_delete(&mut m, out).unwrap());
        let out = confirm_and_delete_with(&m, &[m.find(S).unwrap().0], &[], yes).unwrap();
        assert!(matches!(out, Outcome::Deleted));
        assert!(!path.exists());
        assert!(!after_delete(&mut m, Outcome::Quit).unwrap());
    }
}
