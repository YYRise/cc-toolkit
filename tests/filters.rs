//! End-to-end checks of the session filter flags of `cck sessions`.

use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

const SHOP_NEW: &str = "00000001-0000-4000-8000-000000000001";
const SHOP_OLD: &str = "00000002-0000-4000-8000-000000000002";
const BLOG: &str = "00000003-0000-4000-8000-000000000003";

/// Writes a transcript under `projects/<dir>` last modified `age_days` ago.
fn session(config: &Path, dir: &str, cwd: &str, id: &str, branch: Option<&str>, age_days: u64) {
    let project = config.join("projects").join(dir);
    fs::create_dir_all(&project).unwrap();
    let branch = branch.map_or(String::new(), |b| format!(r#","gitBranch":"{b}""#));
    let text = format!(
        concat!(
            r#"{{"type":"ai-title","aiTitle":"title {id}"}}"#,
            "\n",
            r#"{{"type":"user","cwd":"{cwd}"{branch},"message":{{"role":"user","content":"rotate the KMS key"}}}}"#,
            "\n"
        ),
        id = &id[..8],
        cwd = cwd,
        branch = branch
    );
    let path = project.join(format!("{id}.jsonl"));
    fs::write(&path, text).unwrap();
    let when = SystemTime::now() - Duration::from_secs(age_days * 86_400 + 60);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

fn fixture() -> tempfile::TempDir {
    let config = tempfile::tempdir().unwrap();
    let c = config.path();
    session(c, "-w-shop", "/w/shop", SHOP_NEW, Some("main"), 1);
    session(c, "-w-shop", "/w/shop", SHOP_OLD, Some("feat/Pay"), 10);
    session(c, "-w-blog", "/w/blog", BLOG, None, 40);
    config
}

fn cck(config: &Path, args: &[&str]) -> std::process::Output {
    let cwd = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_cck"))
        .args(args)
        .current_dir(cwd.path())
        .env("CLAUDE_CONFIG_DIR", config)
        .env("XDG_DATA_HOME", config.join("xdg-data"))
        .env("LANG", "en_US.UTF-8")
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .output()
        .unwrap()
}

/// Ids (first 8 chars) in the JSON output, in order.
fn ids(out: &std::process::Output) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap()[..8].to_string())
        .collect()
}

#[test]
fn project_implies_all_projects_and_filters_case_insensitively() {
    let config = fixture();
    // No -a, and the working directory has no project: --project looks everywhere.
    let out = cck(config.path(), &["s", "--json", "--project", "SHOP"]);
    assert_eq!(ids(&out), ["00000001", "00000002"]);
    let out = cck(config.path(), &["s", "--json", "--project", "blog"]);
    assert_eq!(ids(&out), ["00000003"]);
}

#[test]
fn time_filters() {
    let config = fixture();
    let run = |args: &[&str]| {
        let mut a = vec!["s", "--json", "-a"];
        a.extend_from_slice(args);
        ids(&cck(config.path(), &a))
    };
    assert_eq!(run(&["--since", "3d"]), ["00000001"]);
    assert_eq!(run(&["--since", "2w"]), ["00000001", "00000002"]);
    assert_eq!(run(&["--before", "3d"]), ["00000002", "00000003"]);
    assert_eq!(run(&["--since", "3d", "--before", "1h"]), ["00000001"]);
    assert!(run(&["--since", "3d", "--before", "2d"]).is_empty());
    assert_eq!(
        run(&["--since", "2000-01-01", "--before", "2000-01-02"]).len(),
        0
    );
    assert_eq!(run(&["--since", "2000-01-01"]).len(), 3);
}

#[test]
fn branch_json_field_and_filter() {
    let config = fixture();
    let out = cck(config.path(), &["s", "--json", "-a"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let branch = |id: &str| {
        v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap()["branch"]
            .clone()
    };
    assert_eq!(branch(SHOP_NEW), "main");
    assert_eq!(branch(SHOP_OLD), "feat/Pay");
    assert!(branch(BLOG).is_null());

    let out = cck(config.path(), &["s", "--json", "-a", "--branch", "PAY"]);
    assert_eq!(ids(&out), ["00000002"]);
}

#[test]
fn due_and_combined_filters() {
    let config = fixture();
    // 40 days idle with the default 30-day cleanup: past due.
    let out = cck(config.path(), &["s", "--json", "-a", "--due"]);
    assert_eq!(ids(&out), ["00000003"]);
    let out = cck(
        config.path(),
        &[
            "s",
            "--json",
            "--project",
            "shop",
            "--branch",
            "main",
            "--since",
            "3d",
        ],
    );
    assert_eq!(ids(&out), ["00000001"]);
    // AND: a project and a branch that no session has together.
    let out = cck(
        config.path(),
        &["s", "--json", "--project", "blog", "--branch", "main"],
    );
    assert!(ids(&out).is_empty());
    // Nothing is a favorite or running here.
    assert!(ids(&cck(config.path(), &["s", "--json", "-a", "--fav"])).is_empty());
    assert!(ids(&cck(config.path(), &["s", "--json", "-a", "--running"])).is_empty());
}

#[test]
fn search_only_looks_at_the_filtered_sessions() {
    let config = fixture();
    // All three transcripts contain the words.
    let all = cck(config.path(), &["s", "--json", "-a", "--search", "kms key"]);
    assert_eq!(ids(&all).len(), 3);
    let out = cck(
        config.path(),
        &[
            "s",
            "--json",
            "--search",
            "kms key",
            "--project",
            "shop",
            "--since",
            "3d",
        ],
    );
    assert_eq!(ids(&out), ["00000001"]);
}

#[test]
fn list_shows_the_filters() {
    let config = fixture();
    let out = cck(
        config.path(),
        &["s", "-l", "--since", "3d", "--project", "shop"],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("filter: project: shop, since 3d"), "{text}");
    assert!(text.contains("title 00000001") && !text.contains("title 00000002"));
    let out = cck(config.path(), &["s", "-l", "--lang", "zh", "--fav"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("没有符合过滤条件")
    );
}

#[test]
fn invalid_when_and_conflicts_are_clap_errors() {
    let config = fixture();
    let out = cck(config.path(), &["s", "--since", "3x"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("invalid time '3x'"), "{err}");
    let out = cck(
        config.path(),
        &["s", "--lang", "zh", "--before", "yesterday"],
    );
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("无法识别的时间")
    );

    let cases: [&[&str]; 4] = [
        &["s", "--open", "0000", "--fav"],
        &["s", "--open", "0000", "--since", "1d"],
        &["s", "--export", "0000", "--project", "x"],
        &["s", "--export", "0000", "--branch", "x"],
    ];
    for args in cases {
        let out = cck(config.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("cannot be used with"), "{args:?}: {err}");
    }
}

#[test]
fn new_tab_needs_open() {
    let config = fixture();
    let out = cck(config.path(), &["s", "--new-tab"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("--open"), "{err}");
}

/// The current session is recognised before anything is typed or opened.
#[test]
fn opening_the_current_session_does_nothing() {
    let config = fixture();
    let cwd = tempfile::tempdir().unwrap();
    for lang in ["en", "zh"] {
        let out = Command::new(env!("CARGO_BIN_EXE_cck"))
            .args(["s", "--lang", lang, "--open", &SHOP_NEW[..8]])
            .current_dir(cwd.path())
            .env("CLAUDE_CONFIG_DIR", config.path())
            .env("XDG_DATA_HOME", config.path().join("xdg-data"))
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", SHOP_NEW)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("PATH", "/nonexistent")
            .output()
            .unwrap();
        assert!(out.status.success(), "{lang}");
        let text = String::from_utf8(out.stdout).unwrap();
        let want = if lang == "en" {
            "current session"
        } else {
            "当前会话"
        };
        assert!(text.contains(want) && text.contains(SHOP_NEW), "{text}");
    }
}
