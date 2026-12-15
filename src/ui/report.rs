//! Output for scripts and Claude Code: `--json`, `--search` and the SessionStart hook.

use super::leftovers::LeftoverItem;
use super::{Model, display_title, project_label, session_columns, use_color};
use crate::claude::delete::PartKind;
use crate::claude::parse::{Role, preview_messages};
use crate::claude::running::live_registrations;
use crate::claude::session::{Group, Session};
use crate::claude::shells::{self, Owner};
use crate::i18n::lang;
use anyhow::{Result, bail};
use chrono::{DateTime, Local};
use rayon::prelude::*;
use serde::Serialize;
use std::fs::File;
use std::io::BufReader;

/// Favorites closer than this to Claude Code's cleanup are mentioned at session start.
const WARN_DAYS: i64 = super::SOON_DAYS;
/// Matching messages shown per session.
const SNIPPETS: usize = 3;

#[derive(Serialize)]
struct SessionJson<'a> {
    id: &'a str,
    title: &'a str,
    /// The project, `~`-shortened.
    project: String,
    /// Directory the session ran in, if recorded.
    dir: Option<&'a str>,
    /// Git branch recorded in the transcript (the last one), null if unknown.
    branch: Option<&'a str>,
    /// Last change, local time.
    modified: String,
    /// Bytes deleting it would free (transcript and attachments).
    size: u64,
    running: bool,
    favorite: bool,
    /// Days until Claude Code's cleanup (cleanupPeriodDays) may delete it.
    days_left: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    matches: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    snippets: Vec<Snippet>,
}

#[derive(Serialize)]
struct Snippet {
    role: &'static str,
    text: String,
}

#[derive(Serialize)]
struct ListJson<'a> {
    sessions: Vec<SessionJson<'a>>,
    /// In the list only, not in search results.
    #[serde(skip_serializing_if = "Option::is_none")]
    leftovers: Option<Vec<LeftoverJson<'a>>>,
    /// A directory where transcripts could not be looked for (a link into a disk not
    /// mounted, say): `leftovers` is then empty for not knowing, not for having none.
    /// In the list only, and only then.
    #[serde(skip_serializing_if = "Option::is_none")]
    leftovers_unreadable: Option<String>,
}

/// Data of a session whose transcript is gone. It cannot be opened. Its first prompt
/// is left out: the Claude Code plugin feeds this JSON to the model, and a leftover is
/// often a session whose transcript was deleted on purpose.
#[derive(Serialize)]
struct LeftoverJson<'a> {
    id: &'a str,
    /// The project, `~`-shortened, if known.
    project: Option<&'a str>,
    /// Directory the session ran in, if known.
    dir: Option<&'a str>,
    /// Last change, local time.
    modified: String,
    /// Bytes deleting it would free.
    size: u64,
    parts: Vec<PartJson>,
}

#[derive(Serialize)]
struct PartJson {
    /// `projects`, `session-env`, `file-history` or `tasks`.
    kind: &'static str,
    path: String,
    size: u64,
}

fn leftover_json<'a>(model: &Model, item: &'a LeftoverItem) -> LeftoverJson<'a> {
    LeftoverJson {
        id: item.id(),
        project: item.project.as_deref(),
        dir: item.dir.as_deref(),
        modified: DateTime::<Local>::from(item.modified())
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        size: item.size(),
        parts: item
            .leftover
            .parts
            .iter()
            .filter_map(|p| {
                Some(PartJson {
                    kind: PartKind::of(&model.config, &p.path)?.name(),
                    path: p.path.to_string_lossy().into_owned(),
                    size: p.size,
                })
            })
            .collect(),
    }
}

fn session_json<'a>(model: &Model, s: &'a Session, g: &'a Group) -> SessionJson<'a> {
    SessionJson {
        id: &s.id,
        title: &s.title,
        project: project_label(g),
        dir: s.cwd.as_deref().or(g.cwd.as_deref()),
        branch: s.branch.as_deref(),
        modified: DateTime::<Local>::from(s.modified)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        size: s.total_size(),
        running: model.is_running(s),
        favorite: model.is_favorite(s),
        days_left: model.days_left(s),
        matches: None,
        snippets: Vec::new(),
    }
}

/// `cck sessions --list --json`: the list in its on-screen order, then the leftovers.
pub fn print_json(model: &Model) -> Result<()> {
    let sessions = model
        .ordered()
        .into_iter()
        .map(|(s, g)| session_json(model, s, g))
        .collect();
    let leftovers = model
        .leftovers
        .iter()
        .map(|i| leftover_json(model, i))
        .collect();
    let list = ListJson {
        sessions,
        leftovers: Some(leftovers),
        leftovers_unreadable: model
            .leftovers_unreadable
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
    };
    println!("{}", serde_json::to_string_pretty(&list)?);
    Ok(())
}

/// A session with the messages that contain every search term.
struct Hit<'a> {
    session: &'a Session,
    group: &'a Group,
    matches: usize,
    snippets: Vec<Snippet>,
}

/// `cck sessions --search <text>`: sessions with a message (or title) containing every
/// word of `query`, ignoring case, newest first.
pub fn search(model: &Model, query: &str, json: bool) -> Result<()> {
    let l = lang();
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
        bail!("{}", l.search_empty());
    }
    let mut all: Vec<(&Session, &Group)> = model
        .groups
        .iter()
        .flat_map(|g| g.sessions.iter().map(move |s| (s, g)))
        .collect();
    all.sort_by_key(|(s, _)| std::cmp::Reverse(s.modified));
    let hits: Vec<Hit> = all
        .par_iter()
        .filter_map(|&(s, g)| search_session(s, g, &terms))
        .collect();

    if json {
        let sessions = hits
            .into_iter()
            .map(|h| SessionJson {
                matches: Some(h.matches),
                snippets: h.snippets,
                ..session_json(model, h.session, h.group)
            })
            .collect();
        let list = ListJson {
            sessions,
            leftovers: None,
            leftovers_unreadable: None,
        };
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    let messages: usize = hits.iter().map(|h| h.matches).sum();
    println!("{}", l.search_summary(hits.len(), messages));
    let color = use_color();
    for h in &hits {
        let mut line = session_columns(model, h.session, 60, color);
        if model.all {
            line += &format!("  · {}", project_label(h.group));
        }
        println!();
        println!("  {line}");
        for sn in &h.snippets {
            println!("      [{}] {}", sn.role, sn.text);
        }
    }
    Ok(())
}

fn search_session<'a>(s: &'a Session, g: &'a Group, terms: &[String]) -> Option<Hit<'a>> {
    let has_all = |text: &str| {
        let lower = text.to_lowercase();
        terms.iter().all(|t| lower.contains(t.as_str()))
    };
    let messages = File::open(&s.path)
        .and_then(|f| preview_messages(BufReader::with_capacity(256 * 1024, f), usize::MAX))
        .unwrap_or_default();
    let mut matches = 0;
    let mut snippets = Vec::new();
    for (role, text) in &messages {
        if !has_all(text) {
            continue;
        }
        matches += 1;
        if snippets.len() < SNIPPETS {
            snippets.push(Snippet {
                role: match role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                },
                text: snippet(text, &terms[0]),
            });
        }
    }
    (matches > 0 || has_all(display_title(s))).then_some(Hit {
        session: s,
        group: g,
        matches,
        snippets,
    })
}

/// Chars kept before and after the first match in a snippet.
const BEFORE: usize = 30;
const AFTER: usize = 90;

/// One line of `text` around the first (case-insensitive) occurrence of `term`.
fn snippet(text: &str, term: &str) -> String {
    let fold = |s: &str| -> Vec<char> {
        s.chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect()
    };
    let chars: Vec<char> = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let hay = fold(&chars.iter().collect::<String>());
    let needle = fold(term);
    let at = (!needle.is_empty())
        .then(|| {
            hay.windows(needle.len())
                .position(|w| w == needle.as_slice())
        })
        .flatten()
        .unwrap_or(0);
    let start = at.saturating_sub(BEFORE);
    let end = (at + needle.len() + AFTER).min(chars.len());
    let body: String = chars[start..end].iter().collect();
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}{body}{}",
        if start > 0 { "…" } else { "" },
        if end < chars.len() { "…" } else { "" }
    )
}

/// `cck hook session-start`, run by the plugin's SessionStart hook: mentions favorites
/// that Claude Code's cleanup will delete soon and background commands left running
/// by sessions that exited. Prints nothing when there is nothing to say, and never
/// fails: a hook must not get in the way of starting a session.
pub fn session_start(model: &Model) {
    let l = lang();
    let mut lines = Vec::new();
    let mut expiring: Vec<(&Session, i64)> = model
        .groups
        .iter()
        .flat_map(|g| &g.sessions)
        .filter(|s| model.is_favorite(s))
        .map(|s| (s, model.days_left(s)))
        .filter(|&(_, d)| d <= WARN_DAYS)
        .collect();
    expiring.sort_by_key(|&(_, d)| d);
    if !expiring.is_empty() {
        let items: Vec<String> = expiring
            .iter()
            .map(|(s, d)| l.expiring_item(display_title(s), *d))
            .collect();
        lines.push(l.favorites_expiring(&items, model.cleanup_days));
    }
    let live = live_registrations(&model.config);
    if let Ok(found) = shells::find(&live, std::process::id() as i32) {
        let orphans = found.iter().filter(|s| s.owner == Owner::Orphan).count();
        if orphans > 0 {
            lines.push(l.orphan_commands(orphans));
        }
    }
    if lines.is_empty() {
        return;
    }
    let out = serde_json::json!({ "systemMessage": lines.join("\n") });
    println!("{out}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_center_on_the_match() {
        assert_eq!(snippet("short text", "text"), "short text");
        let long = format!("{}KMS key{}", "a".repeat(50), "b".repeat(200));
        let s = snippet(&long, "kms");
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.contains("KMS key"));
        assert_eq!(s.chars().count(), 1 + BEFORE + 3 + AFTER + 1);
        // Newlines become spaces; an absent term starts at the beginning.
        assert_eq!(snippet("a\nb", "zz"), "a b");
        assert_eq!(snippet("配置 KMS 加密", "kms"), "配置 KMS 加密");
    }
}
