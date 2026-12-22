//! Session filters: the `--project/--since/--before/--fav/--running/--due/--branch`
//! flags of `cck sessions`. All given filters must match (AND).

use super::{Model, project_label};
use crate::claude::session::{Group, Session};
use crate::i18n::lang;
use chrono::{Local, NaiveDate, TimeZone};
use std::time::{Duration, SystemTime};

/// A `--since` / `--before` bound: the text as typed, for display, and the instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub raw: String,
    pub at: SystemTime,
}

/// Clap value parser for `--since` / `--before`; errors are localized.
pub fn parse_when_arg(s: &str) -> Result<When, String> {
    parse_when(s, SystemTime::now())
        .map(|at| When {
            raw: s.to_string(),
            at,
        })
        .ok_or_else(|| lang().invalid_when(s))
}

/// `<N>h`, `<N>d`, `<N>w` (that long before `now`) or `YYYY-MM-DD` (local midnight).
pub fn parse_when(s: &str, now: SystemTime) -> Option<SystemTime> {
    let s = s.trim();
    if let Some(unit) = s.chars().last().filter(|c| matches!(c, 'h' | 'd' | 'w')) {
        let digits = &s[..s.len() - 1];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u64 = digits.parse().ok()?;
        let per_unit = match unit {
            'h' => 3_600,
            'd' => 86_400,
            _ => 7 * 86_400,
        };
        return now.checked_sub(Duration::from_secs(n.checked_mul(per_unit)?));
    }
    let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    // `earliest`: a midnight skipped by a DST change has no instant, an ambiguous one
    // has two; None only in the first case.
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(SystemTime::from)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// Case-insensitive substring of the project path or label.
    pub project: Option<String>,
    /// Last modified at or after.
    pub since: Option<When>,
    /// Last modified before.
    pub before: Option<When>,
    pub fav: bool,
    pub running: bool,
    /// Within [`super::SOON_DAYS`] of Claude Code's cleanup (the ⌛ mark).
    pub due: bool,
    /// Case-insensitive substring of the git branch.
    pub branch: Option<String>,
}

impl Filters {
    pub fn any(&self) -> bool {
        *self != Filters::default()
    }

    /// Whether `s`, in group `g`, passes every filter.
    pub fn matches(&self, model: &Model, s: &Session, g: &Group) -> bool {
        if let Some(p) = &self.project {
            let p = p.to_lowercase();
            let path = g.cwd.as_deref().unwrap_or(&g.project_dir).to_lowercase();
            if !path.contains(&p) && !project_label(g).to_lowercase().contains(&p) {
                return false;
            }
        }
        if self.since.as_ref().is_some_and(|w| s.modified < w.at)
            || self.before.as_ref().is_some_and(|w| s.modified >= w.at)
        {
            return false;
        }
        if self.fav && !model.is_favorite(s) {
            return false;
        }
        if self.running && !model.is_running(s) {
            return false;
        }
        if self.due && model.expiry_mark(s).is_none() {
            return false;
        }
        if let Some(b) = &self.branch {
            let b = b.to_lowercase();
            if !s
                .branch
                .as_deref()
                .is_some_and(|sb| sb.to_lowercase().contains(&b))
            {
                return false;
            }
        }
        true
    }

    /// The active filters in the UI language, for the finder header.
    pub fn describe(&self) -> String {
        let l = lang();
        let mut parts = Vec::new();
        if let Some(p) = &self.project {
            parts.push(l.filter_project(p));
        }
        if let Some(w) = &self.since {
            parts.push(l.filter_since(&w.raw));
        }
        if let Some(w) = &self.before {
            parts.push(l.filter_before(&w.raw));
        }
        if self.fav {
            parts.push(l.filter_fav().to_string());
        }
        if self.running {
            parts.push(l.filter_running().to_string());
        }
        if self.due {
            parts.push(l.filter_due().to_string());
        }
        if let Some(b) = &self.branch {
            parts.push(l.filter_branch(b));
        }
        format!("{}: {}", l.active_filters_label(), parts.join(", "))
    }
}

impl Model {
    /// Drops what the filters reject, and groups left empty.
    pub(super) fn apply_filters(&mut self) {
        if !self.filters.any() {
            return;
        }
        let mut groups = std::mem::take(&mut self.groups);
        for g in &mut groups {
            let sessions = std::mem::take(&mut g.sessions);
            let keep: Vec<bool> = sessions
                .iter()
                .map(|s| self.filters.matches(self, s, g))
                .collect();
            g.sessions = sessions
                .into_iter()
                .zip(keep)
                .filter_map(|(s, k)| k.then_some(s))
                .collect();
        }
        groups.retain(|g| !g.sessions.is_empty());
        self.groups = groups;
    }
}

/// The hidden tags of a session row, for the finder's search text: `is:fav`, `is:run`,
/// `is:due`, `p:<project>`, `b:<branch>`. Same English words in every UI language.
pub fn row_tags(model: &Model, s: &Session, project_name: &str) -> Vec<String> {
    let no_space = |t: &str| t.split_whitespace().collect::<Vec<_>>().join("_");
    let mut tags = Vec::new();
    if model.is_favorite(s) {
        tags.push("is:fav".to_string());
    }
    if model.is_running(s) {
        tags.push("is:run".to_string());
    }
    if model.expiry_mark(s).is_some() {
        tags.push("is:due".to_string());
    }
    if !project_name.is_empty() {
        tags.push(format!("p:{}", no_space(project_name)));
    }
    if let Some(b) = s.branch.as_deref().filter(|b| !b.is_empty()) {
        tags.push(format!("b:{}", no_space(b)));
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(now: SystemTime, secs: u64) -> SystemTime {
        now - Duration::from_secs(secs)
    }

    #[test]
    fn when_relative_units() {
        let now = SystemTime::now();
        assert_eq!(parse_when("3h", now), Some(at(now, 3 * 3_600)));
        assert_eq!(parse_when("2d", now), Some(at(now, 2 * 86_400)));
        assert_eq!(parse_when("1w", now), Some(at(now, 7 * 86_400)));
        assert_eq!(parse_when("0d", now), Some(now));
    }

    #[test]
    fn when_date_is_local_midnight() {
        let t = parse_when("2025-03-04", SystemTime::now()).unwrap();
        let local: chrono::DateTime<Local> = t.into();
        assert_eq!(
            local.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2025-03-04 00:00:00"
        );
    }

    #[test]
    fn when_rejects_garbage() {
        let now = SystemTime::now();
        for bad in [
            "",
            "d",
            "3x",
            "3",
            "-1d",
            "1.5d",
            "3 d",
            "2025-13-01",
            "2025-02-30",
            "2025-1-1x",
            "yesterday",
            "99999999999999999999d",
            "18446744073709551615w",
        ] {
            assert_eq!(parse_when(bad, now), None, "{bad:?}");
        }
    }

    const A: &str = "0000000a-0000-4000-8000-00000000000a";
    const B: &str = "0000000b-0000-4000-8000-00000000000b";
    const C: &str = "0000000c-0000-4000-8000-00000000000c";

    /// A: shop, main, fresh, favorite. B: shop, feat/Pay, 3 days, running.
    /// C: blog, no branch, 25 days (5 days before the 30-day cleanup).
    fn model(dir: &std::path::Path) -> Model {
        for (dir_name, cwd, id, branch, age_days) in [
            ("-w-shop", "/w/shop", A, r#","gitBranch":"main""#, 0),
            ("-w-shop", "/w/shop", B, r#","gitBranch":"feat/Pay""#, 3),
            ("-w-blog", "/w/blog", C, "", 25),
        ] {
            let p = dir.join("projects").join(dir_name);
            std::fs::create_dir_all(&p).unwrap();
            let path = p.join(format!("{id}.jsonl"));
            let line = format!(r#"{{"type":"user","cwd":"{cwd}"{branch}}}"#);
            std::fs::write(&path, line + "\n").unwrap();
            let t = SystemTime::now() - Duration::from_secs(age_days * 86_400 + 60);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        let mut m =
            Model::load_test(dir.to_path_buf(), "/w".into(), true, &dir.join("fav.json")).unwrap();
        m.favorites.toggle(&[A.to_string()]);
        m.running.insert(B.to_string());
        m
    }

    /// Ids (first 8 chars) left by `f`, newest first.
    fn kept(dir: &std::path::Path, f: Filters) -> Vec<String> {
        let mut m = model(dir);
        m.filters = f;
        m.apply_filters();
        m.ordered()
            .iter()
            .map(|(s, _)| s.id[..8].to_string())
            .collect()
    }

    /// `--renew` with a filter renews what the filter keeps and nothing else.
    #[test]
    fn renew_by_filter_touches_only_the_matched_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let mut m = model(d);
        m.filters = Filters {
            due: true,
            ..Filters::default()
        };
        m.apply_filters();
        let path = |id: &str| {
            d.join("projects")
                .join(if id == C { "-w-blog" } else { "-w-shop" })
                .join(format!("{id}.jsonl"))
        };
        let age = |id: &str| {
            SystemTime::now()
                .duration_since(std::fs::metadata(path(id)).unwrap().modified().unwrap())
                .unwrap()
        };
        let before_b = std::fs::metadata(path(B)).unwrap().modified().unwrap();
        let bytes = std::fs::read(path(C)).unwrap();
        crate::ui::open::renew(&m, &[]).unwrap();
        assert!(age(C) < Duration::from_secs(60));
        assert_eq!(std::fs::read(path(C)).unwrap(), bytes);
        // B was 3 days old and not due: untouched.
        assert_eq!(
            std::fs::metadata(path(B)).unwrap().modified().unwrap(),
            before_b
        );
        // By ID prefix, and a bad prefix renews nothing.
        m.filters = Filters::default();
        m.reload().unwrap();
        crate::ui::open::renew(&m, &[B[..8].to_string()]).unwrap();
        assert!(age(B) < Duration::from_secs(60));
        let a_before = std::fs::metadata(path(A)).unwrap().modified().unwrap();
        assert!(crate::ui::open::renew(&m, &[A.to_string(), "zzzz".into()]).is_err());
        assert_eq!(
            std::fs::metadata(path(A)).unwrap().modified().unwrap(),
            a_before
        );
    }

    #[test]
    fn each_filter_alone_and_combined() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let f = Filters::default;
        assert_eq!(kept(d, f()).len(), 3);
        let one = |f: Filters, id: &str| assert_eq!(kept(d, f), [&id[..8]], "{id}");
        one(Filters { fav: true, ..f() }, A);
        one(
            Filters {
                running: true,
                ..f()
            },
            B,
        );
        one(Filters { due: true, ..f() }, C);
        one(
            Filters {
                branch: Some("PAY".into()),
                ..f()
            },
            B,
        );
        one(
            Filters {
                project: Some("Blog".into()),
                ..f()
            },
            C,
        );
        let w = |s: &str| parse_when_arg(s).ok();
        one(
            Filters {
                since: w("1d"),
                ..f()
            },
            A,
        );
        one(
            Filters {
                before: w("20d"),
                ..f()
            },
            C,
        );
        // AND: shop and running and recent enough.
        one(
            Filters {
                project: Some("shop".into()),
                running: true,
                since: w("1w"),
                ..f()
            },
            B,
        );
        // Contradicting filters leave nothing; a session without a branch never matches
        // --branch.
        assert!(
            kept(
                d,
                Filters {
                    fav: true,
                    running: true,
                    ..f()
                }
            )
            .is_empty()
        );
        assert!(
            kept(
                d,
                Filters {
                    branch: Some("main".into()),
                    project: Some("blog".into()),
                    ..f()
                }
            )
            .is_empty()
        );
        // The project path is searched, not only its name.
        assert_eq!(
            kept(
                d,
                Filters {
                    project: Some("/w/".into()),
                    ..f()
                }
            )
            .len(),
            3
        );
    }

    #[test]
    fn row_tags_follow_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let m = model(dir.path());
        let tags = |id: &str| {
            let (s, g) = m.find(id).unwrap();
            row_tags(&m, s, project_label(g).rsplit('/').next().unwrap())
        };
        assert_eq!(tags(A), ["is:fav", "p:shop", "b:main"]);
        assert_eq!(tags(B), ["is:run", "p:shop", "b:feat/Pay"]);
        assert_eq!(tags(C), ["is:due", "p:blog"]);
    }

    #[test]
    fn describe_lists_active_filters() {
        let f = Filters {
            project: Some("shop".into()),
            since: parse_when_arg("3d").ok(),
            fav: true,
            ..Filters::default()
        };
        let text = f.describe();
        assert!(text.contains("shop") && text.contains("3d"), "{text}");
        assert!(f.any() && !Filters::default().any());
    }

    #[test]
    fn invalid_when_error_names_the_value() {
        let e = parse_when_arg("3x").unwrap_err();
        assert!(e.contains("3x"));
    }
}
