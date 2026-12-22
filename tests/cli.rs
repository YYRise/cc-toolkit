//! End-to-end checks of the `cck` binary in list mode (stdout is not a terminal).

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

/// A config dir with one project (for `cwd`) holding `n` sessions.
fn fixture(cwd: &Path, n: usize) -> tempfile::TempDir {
    let config = tempfile::tempdir().unwrap();
    let encoded: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let project = config.path().join("projects").join(encoded);
    fs::create_dir_all(&project).unwrap();
    for i in 0..n {
        let id = format!("{:08x}-0000-4000-8000-{:012x}", i, i);
        let line = format!(r#"{{"type":"ai-title","aiTitle":"title {i}"}}"#);
        fs::write(project.join(format!("{id}.jsonl")), line + "\n").unwrap();
    }
    config
}

fn cck(config: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cck"));
    cmd.args(["sessions", "--list"])
        .current_dir(cwd)
        .env("CLAUDE_CONFIG_DIR", config)
        // The favorites file is under XDG_DATA_HOME: one in the temporary config keeps
        // cck away from the real one.
        .env("XDG_DATA_HOME", config.join("xdg-data"))
        .env("PWD", cwd)
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES");
    cmd
}

#[test]
fn list_follows_locale() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);

    let en = cck(config.path(), &cwd)
        .env("LANG", "en_US.UTF-8")
        .output()
        .unwrap();
    let en = String::from_utf8(en.stdout).unwrap();
    assert!(
        en.contains("1 session (most recently modified first)"),
        "{en}"
    );
    assert!(en.contains("title 0"));

    let zh = cck(config.path(), &cwd)
        .env("LANG", "zh_CN.UTF-8")
        .output()
        .unwrap();
    let zh = String::from_utf8(zh.stdout).unwrap();
    assert!(zh.contains("共 1 个会话"), "{zh}");

    let forced = cck(config.path(), &cwd)
        .env("LANG", "zh_CN.UTF-8")
        .env("CCK_LANG", "en")
        .output()
        .unwrap();
    assert!(
        String::from_utf8(forced.stdout)
            .unwrap()
            .contains("1 session")
    );
}

#[test]
fn missing_project_exits_with_hint() {
    let cwd = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let out = cck(config.path(), cwd.path())
        .env("LANG", "en_US.UTF-8")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("--all-projects")
    );
}

#[test]
fn closed_pipe_does_not_panic() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    // Enough output to overflow the pipe buffer after the reader goes away.
    let config = fixture(&cwd, 2000);
    let mut child = cck(config.path(), &cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 16];
    child.stdout.take().unwrap().read_exact(&mut first).unwrap(); // read a little, then close
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
}

/// cck reads favorites from the test's own directory, not the user's real file.
#[test]
fn tests_have_their_own_favorites() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let list = || {
        let out = cck(config.path(), &cwd).output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(!list().contains('★'));
    let file = config.path().join("xdg-data/cck/favorites.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let id = "00000000-0000-4000-8000-000000000000";
    fs::write(&file, format!(r#"{{"version":1,"sessions":["{id}"]}}"#)).unwrap();
    assert!(list().contains("★ title 0"), "{}", list());
}

#[test]
fn version_flags() {
    for flag in ["-v", "-V", "--version"] {
        let out = Command::new(env!("CARGO_BIN_EXE_cck"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(out.status.success(), "{flag}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            stdout.trim(),
            format!("cck {}", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

#[test]
fn lang_flag_overrides_locale() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let run = |args: &[&str]| {
        let out = cck(config.path(), &cwd)
            .env("CCK_LANG", "zh")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(run(&["--lang", "en"]).contains("1 session"));
    assert!(run(&["--lang=zh"]).contains("1 个会话"));
}

#[test]
fn help_follows_language() {
    let help = |lang: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_cck"))
            .args(["--lang", lang, "sessions", "--help"])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(help("zh").contains("用法: cck sessions"));
    assert!(help("zh").contains("用编号菜单"));
    assert!(help("en").contains("Usage: cck sessions"));
    assert!(help("en").contains("numbered menu"));
}

/// Output of `cck --lang <lang> completions <shell>`.
fn completions(lang: &str, shell: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_cck"))
        .args(["--lang", lang, "completions", shell])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{shell}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn completions_for_every_shell() {
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let script = completions("en", shell);
        let words: Vec<&str> = script
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .map(|w| w.trim_start_matches('-'))
            .collect();
        for name in ["sessions", "tasks", "completions", "all-projects", "lang"] {
            assert!(words.contains(&name), "{shell}: no {name}");
        }
        // The command for Claude Code hooks is hidden.
        assert!(!words.contains(&"hook"), "{shell}: offers hook");
    }
}

#[test]
fn completions_follow_language() {
    assert!(completions("zh", "fish").contains("浏览、搜索、恢复和删除本地会话"));
    assert!(completions("en", "fish").contains("Browse, search, resume and delete"));
}

/// Descriptions are escaped: the scripts parse in both languages. Skips a shell
/// that is not installed.
#[test]
fn completion_scripts_parse() {
    let dir = tempfile::tempdir().unwrap();
    for (shell, check) in [("bash", "-n"), ("zsh", "-n"), ("fish", "--no-execute")] {
        for lang in ["zh", "en"] {
            let path = dir.path().join(format!("cck.{lang}.{shell}"));
            fs::write(&path, completions(lang, shell)).unwrap();
            match Command::new(shell).arg(check).arg(&path).output() {
                Ok(out) => {
                    let err = String::from_utf8_lossy(&out.stderr);
                    assert!(out.status.success(), "{shell} {lang}: {err}");
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("{shell} is not installed: skipped");
                    break;
                }
                Err(e) => panic!("{shell}: {e}"),
            }
        }
    }
}

#[test]
fn options_without_a_command_show_the_help() {
    for (args, expect) in [
        (&[][..], None),
        (&["--lang", "zh"][..], Some("用法: cck")),
        (&["--lang", "en"][..], Some("Usage: cck")),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_cck"))
            .args(args)
            .env("CCK_LANG", "en")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            err.contains(expect.unwrap_or("Usage: cck")),
            "{args:?}: {err}"
        );
        assert!(err.contains("cck s --help"), "{args:?}: {err}");
        assert!(!err.contains("requires a subcommand"), "{args:?}: {err}");
        assert!(
            !err.contains('\x1b'),
            "{args:?}: color codes in piped output"
        );
    }
}

#[test]
fn piped_list_has_no_color_codes() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 2);
    // Mark the first session as running, held by this (live) test process.
    let sessions = config.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let pid = std::process::id();
    fs::write(
        sessions.join(format!("{pid}.json")),
        format!(r#"{{"pid":{pid},"sessionId":"00000000-0000-4000-8000-000000000000"}}"#),
    )
    .unwrap();

    let out = cck(config.path(), &cwd)
        .env("CCK_LANG", "en")
        .output()
        .unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("● running"), "{out}");
    assert!(!out.contains('\x1b'), "{out:?}");
}

/// `cck` with the fixture's config and a private favorites file.
fn cck_with(config: &Path, cwd: &Path, data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cck"));
    cmd.args(args)
        .current_dir(cwd)
        .env("CLAUDE_CONFIG_DIR", config)
        .env("XDG_DATA_HOME", data)
        .env("PWD", cwd)
        .env("LANG", "en_US.UTF-8")
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES");
    cmd
}

#[test]
fn json_list_and_content_search() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 2);
    let data = tempfile::tempdir().unwrap();
    let project = fs::read_dir(config.path().join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let first = project.join("00000000-0000-4000-8000-000000000000.jsonl");
    let mut text = fs::read_to_string(&first).unwrap();
    text +=
        r#"{"type":"user","message":{"role":"user","content":"Rotate the KMS key every year"}}"#;
    text += "\n";
    fs::write(&first, text).unwrap();

    let out = cck_with(config.path(), &cwd, data.path(), &["s", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let sessions = v["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(
        sessions
            .iter()
            .all(|s| s["favorite"] == false && s["days_left"] == 30)
    );

    let out = cck_with(
        config.path(),
        &cwd,
        data.path(),
        &["s", "--search", "kms YEAR", "--json"],
    )
    .output()
    .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hits = v["sessions"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{v}");
    assert_eq!(hits[0]["id"], "00000000-0000-4000-8000-000000000000");
    assert_eq!(hits[0]["matches"], 1);
    assert_eq!(hits[0]["snippets"][0]["role"], "user");

    let out = cck_with(
        config.path(),
        &cwd,
        data.path(),
        &["s", "--search", "nothing-like-this"],
    )
    .output()
    .unwrap();
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("0 sessions matched")
    );
}

#[test]
fn session_start_hook_warns_about_expiring_favorites() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let data = tempfile::tempdir().unwrap();
    let hook = |config: &Path| {
        let out = cck_with(config, &cwd, data.path(), &["hook", "session-start"])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    // No favorites: nothing about them.
    assert!(!hook(config.path()).contains("favorite"));

    let favorites = data.path().join("cck/favorites.json");
    fs::create_dir_all(favorites.parent().unwrap()).unwrap();
    fs::write(
        &favorites,
        r#"{"version":1,"sessions":["00000000-0000-4000-8000-000000000000"]}"#,
    )
    .unwrap();
    // 30 days left: still nothing. With a 5-day period it is close enough to mention.
    assert!(!hook(config.path()).contains("favorite"));
    fs::write(
        config.path().join("settings.json"),
        r#"{"cleanupPeriodDays":5}"#,
    )
    .unwrap();
    let out = hook(config.path());
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let msg = v["systemMessage"].as_str().unwrap();
    assert!(
        msg.contains("1 favorite session") && msg.contains("\"title 0\""),
        "{msg}"
    );
}

/// A project directory linked into a disk not mounted: no leftovers are listed, and
/// the list says why.
#[test]
fn leftovers_not_listed_when_a_project_cannot_be_read() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let c = config.path();
    let data = tempfile::tempdir().unwrap();
    leftover(c, "file-history/aaaaaaaa-0000-4000-8000-000000000001", 100);
    let list = |json: bool| {
        let args: &[&str] = if json {
            &["s", "-l", "-a", "--json"]
        } else {
            &["s", "-l", "-a"]
        };
        let out = cck_with(c, &cwd, data.path(), args).output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let json = || serde_json::from_str::<serde_json::Value>(&list(true)).unwrap();
    assert!(list(false).contains("aaaaaaaa"));
    let v = json();
    assert_eq!(
        v["leftovers"][0]["id"], "aaaaaaaa-0000-4000-8000-000000000001",
        "{v}"
    );
    // Only when transcripts could not be looked for.
    assert!(v.get("leftovers_unreadable").is_none(), "{v}");

    std::os::unix::fs::symlink(c.join("Volumes/ext"), c.join("projects/-w-ext")).unwrap();
    // Empty for not knowing, and the JSON says so.
    let v = json();
    assert_eq!(v["leftovers"], serde_json::json!([]), "{v}");
    assert!(
        v["leftovers_unreadable"]
            .as_str()
            .is_some_and(|p| p.ends_with("/projects/-w-ext")),
        "{v}"
    );
    let out = list(false);
    assert!(!out.contains("aaaaaaaa"), "{out}");
    let last = out.lines().last().unwrap().trim();
    assert!(last.starts_with("Leftovers not listed: "), "{out}");
    assert!(
        last.ends_with("/projects/-w-ext cannot be read (a link into a disk not mounted, say), so which transcripts are gone is unknown"),
        "{out}"
    );
}

/// A directory `config/rel` holding one file of `bytes` bytes, both three days old:
/// what a session leaves behind once its transcript is gone.
fn leftover(config: &Path, rel: &str, bytes: usize) {
    let path = config.join(rel);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("f"), "x".repeat(bytes)).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
    for p in [path.join("f"), path] {
        fs::File::open(&p).unwrap().set_modified(old).unwrap();
    }
}

#[test]
fn leftovers_in_the_list_and_in_json() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let c = config.path();
    let data = tempfile::tempdir().unwrap();
    let project = fs::read_dir(c.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    // One leftover of this project, one of a project only the history knows.
    let here = "aaaaaaaa-0000-4000-8000-000000000001";
    let other = "bbbbbbbb-0000-4000-8000-000000000002";
    leftover(c, &format!("projects/{project}/{here}"), 2000);
    leftover(c, &format!("file-history/{other}"), 100);
    let history = [
        serde_json::json!({"display": "fix the login bug", "project": cwd, "sessionId": here}),
        serde_json::json!({"display": "notes", "project": "/w/other", "sessionId": other}),
    ];
    let history: String = history.iter().map(|v| format!("{v}\n")).collect();
    fs::write(c.join("history.jsonl"), &history).unwrap();

    let list = |args: &[&str]| {
        let out = cck_with(c, &cwd, data.path(), args).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    // stdout is a pipe here: first prompts are never printed, in any list.
    let hidden = "(first prompt not shown: output is not a terminal)";
    let no_prompts = |out: &str| {
        for prompt in ["fix the login bug", "notes", "(from prompt history)"] {
            assert!(!out.contains(prompt), "{prompt:?} in {out}");
        }
    };
    // In the project: its own leftover only, after the sessions.
    let out = list(&["s", "-l"]);
    let section = out.find("Leftovers (no transcript) · 1 · ").expect(&out);
    assert!(out.find("title 0").unwrap() < section, "{out}");
    let line = out.lines().find(|l| l.contains("aaaaaaaa")).expect(&out);
    assert!(line.ends_with(hidden), "{out}");
    assert_eq!(out.matches(hidden).count(), 1, "{out}");
    no_prompts(&out);
    // Every project: both, the other one under the project the history names.
    let out = list(&["s", "-l", "-a"]);
    assert!(out.contains("Leftovers (no transcript) · 2 · "), "{out}");
    assert!(out.contains(&format!("/w/other  {hidden}")), "{out}");
    assert_eq!(out.matches(hidden).count(), 2, "{out}");
    no_prompts(&out);

    let json = list(&["s", "--json", "-a"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    // Sessions look exactly as before.
    let mut keys: Vec<&str> = v["sessions"][0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "branch",
            "days_left",
            "dir",
            "favorite",
            "id",
            "modified",
            "project",
            "running",
            "size",
            "title"
        ]
    );
    let leftovers = v["leftovers"].as_array().unwrap();
    assert_eq!(leftovers.len(), 2);
    let mine = leftovers.iter().find(|l| l["id"] == here).unwrap();
    let mut keys: Vec<&str> = mine
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(keys, ["dir", "id", "modified", "parts", "project", "size"]);
    // The first prompts stay out of the JSON, which the plugin hands to the model.
    assert!(
        !json.contains("fix the login bug") && !json.contains("notes"),
        "{json}"
    );
    assert_eq!(mine["project"], v["sessions"][0]["project"]);
    assert_eq!(mine["dir"], cwd.to_str().unwrap());
    assert_eq!(mine["size"], 2000);
    assert_eq!(mine["parts"][0]["kind"], "projects");
    assert!(mine["parts"][0]["path"].as_str().unwrap().ends_with(here));
    let theirs = leftovers.iter().find(|l| l["id"] == other).unwrap();
    assert_eq!(theirs["project"], "/w/other");
    assert_eq!(theirs["parts"][0]["kind"], "file-history");

    // Search results have no leftovers; nothing was deleted or written.
    let v: serde_json::Value =
        serde_json::from_str(&list(&["s", "--search", "title", "--json"])).unwrap();
    assert!(v.get("leftovers").is_none(), "{v}");
    assert!(c.join(format!("projects/{project}/{here}/f")).exists());
    assert!(c.join(format!("file-history/{other}/f")).exists());
    assert_eq!(
        fs::read_to_string(c.join("history.jsonl")).unwrap(),
        history
    );
}

/// A project whose transcripts are all gone still lists what they left behind,
/// instead of saying it has no sessions.
#[test]
fn a_project_with_only_leftovers_lists_them() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 1);
    let c = config.path();
    let data = tempfile::tempdir().unwrap();
    let project = fs::read_dir(c.join("projects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let transcript = fs::read_dir(&project)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(transcript).unwrap();
    let out = cck_with(c, &cwd, data.path(), &["s", "-l"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "no sessions, no leftovers");

    let id = "aaaaaaaa-0000-4000-8000-000000000001";
    let rel = project.strip_prefix(c).unwrap().join(id);
    leftover(c, rel.to_str().unwrap(), 500);
    let out = cck_with(c, &cwd, data.path(), &["s", "-l"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("Leftovers (no transcript) · 1 · "),
        "{stdout}"
    );
    assert!(stdout.contains("aaaaaaaa"), "{stdout}");
    assert!(stdout.contains("(no transcript)"), "{stdout}");
}

/// Shells on this machine to check `cck init` with, each with the arguments that
/// keep the user's startup files out.
fn shells() -> Vec<(&'static str, Vec<&'static str>)> {
    let found = |name: &str| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|d| d.join(name).is_file())
    };
    [
        ("bash", vec!["--norc", "--noprofile"]),
        ("zsh", vec!["-f"]),
        ("fish", vec!["--no-config"]),
    ]
    .into_iter()
    .filter(|(s, _)| found(s))
    .collect()
}

fn init_script(shell: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_cck"))
        .args(["init", shell])
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn init_scripts_parse() {
    for (shell, args) in shells() {
        let mut child = Command::new(shell)
            .args(&args)
            .arg("-n")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(init_script(shell).as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let bad = Command::new(env!("CARGO_BIN_EXE_cck"))
        .args(["init", "tcsh"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}

/// Runs the `cck init` function in `shell` with a stand-in for cck that writes
/// `written` (if any) into `CCK_CD_FILE` and exits 3. Returns the shell's output:
/// the function's status, then the directory it ended in.
fn run_init_function(
    shell: &str,
    args: &[&str],
    written: Option<&str>,
    tmp: &Path,
) -> (String, String) {
    let bin = tempfile::tempdir().unwrap();
    let stand_in = bin.path().join("cck");
    let write = match written {
        Some(_) => r#"printf '%s' "$CCK_WRITE" > "$CCK_CD_FILE""#,
        None => ":",
    };
    fs::write(&stand_in, format!("#!/bin/sh\n{write}\nexit 3\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = match shell {
        "fish" => "cck; echo status=$status; pwd",
        _ => "cck; echo status=$?; pwd",
    };
    let out = Command::new(shell)
        .args(args)
        .arg("-c")
        .arg(format!("{}\n{run}", init_script(shell)))
        .current_dir(tmp)
        .env("PATH", path)
        .env("TMPDIR", tmp.join("t"))
        .env("CCK_WRITE", written.unwrap_or(""))
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let mut lines = stdout.lines();
    let status = lines.next().unwrap_or_default().to_string();
    let dir = lines.next().unwrap_or_default().to_string();
    (status, dir)
}

#[test]
fn init_function_goes_to_the_directory_cck_writes() {
    for (shell, args) in shells() {
        let t = tempfile::tempdir().unwrap();
        let t = t.path().canonicalize().unwrap();
        fs::create_dir(t.join("t")).unwrap();
        let target = t.join("my project");
        fs::create_dir(&target).unwrap();

        let (status, dir) = run_init_function(shell, &args, Some(target.to_str().unwrap()), &t);
        assert_eq!(status, "status=3", "{shell} keeps cck's exit status");
        assert_eq!(dir, target.to_str().unwrap(), "{shell}");
        // The temporary file is gone.
        assert_eq!(fs::read_dir(t.join("t")).unwrap().count(), 0, "{shell}");

        // Nothing written: the shell stays.
        let (status, dir) = run_init_function(shell, &args, None, &t);
        assert_eq!(
            (status.as_str(), dir.as_str()),
            ("status=3", t.to_str().unwrap())
        );
        assert_eq!(fs::read_dir(t.join("t")).unwrap().count(), 0, "{shell}");

        // The file is read as a path, never run.
        let hostile = format!("$(touch {0}/pwned); `touch {0}/pwned2`", t.display());
        let (_, dir) = run_init_function(shell, &args, Some(&hostile), &t);
        assert_eq!(dir, t.to_str().unwrap(), "{shell}");
        assert!(
            !t.join("pwned").exists() && !t.join("pwned2").exists(),
            "{shell}"
        );
    }
}

/// `cck sessions` with `args`, in `cwd` over `config`, in English.
fn cck_plain(config: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cck"))
        .arg("sessions")
        .args(args)
        .current_dir(cwd)
        .env("CLAUDE_CONFIG_DIR", config)
        .env("XDG_DATA_HOME", config.join("xdg-data"))
        .env("PWD", cwd)
        .env("CCK_LANG", "en")
        .output()
        .unwrap()
}

#[test]
fn rename_appends_a_title_line_and_the_list_shows_it() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = fixture(&cwd, 2);
    let id = format!("{:08x}-0000-4000-8000-{:012x}", 1, 1);
    let file = config
        .path()
        .join("projects")
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join(format!("{id}.jsonl"));

    // An ID prefix is enough; the words are joined and whitespace collapsed.
    let out = cck_plain(
        config.path(),
        &cwd,
        &["--rename", &id[..8], "new", "name\there"],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("new name here"));
    let listed = cck(config.path(), &cwd)
        .env("CCK_LANG", "en")
        .output()
        .unwrap();
    let listed = String::from_utf8(listed.stdout).unwrap();
    assert!(listed.contains("new name here"), "{listed}");
    assert!(listed.contains("title 0"), "{listed}");

    // A name of blanks is refused and the file stays as it is.
    let before = fs::read(&file).unwrap();
    let out = cck_plain(config.path(), &cwd, &["--rename", &id, " "]);
    assert!(!out.status.success());
    assert_eq!(fs::read(&file).unwrap(), before);
}

/// The transcript of session `i` of `fixture`.
fn transcript(config: &Path, i: usize) -> std::path::PathBuf {
    let id = format!("{:08x}-0000-4000-8000-{:012x}", i, i);
    config
        .join("projects")
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join(format!("{id}.jsonl"))
}

fn age_days(path: &Path) -> u64 {
    std::time::SystemTime::now()
        .duration_since(fs::metadata(path).unwrap().modified().unwrap())
        .unwrap_or_default()
        .as_secs()
        / 86_400
}

/// Three sessions last changed 40, 28 and 10 days ago (cleanup after 30 days: the
/// first two are due, the third is not).
fn aged_fixture(cwd: &Path) -> tempfile::TempDir {
    let config = fixture(cwd, 3);
    for (i, days) in [(0, 40), (1, 28), (2, 10)] {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400 + 60);
        fs::File::options()
            .write(true)
            .open(transcript(config.path(), i))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    config
}

#[test]
fn renew_by_id_restarts_the_clock_and_leaves_the_content_alone() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = aged_fixture(&cwd);
    let c = config.path();
    let before: Vec<Vec<u8>> = (0..3)
        .map(|i| fs::read(transcript(c, i)).unwrap())
        .collect();

    // An ID prefix is enough.
    let out = cck_plain(c, &cwd, &["--renew", "00000000"]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Renewed 1 session"), "{stdout}");
    assert!(stdout.contains("title 0"), "{stdout}");
    assert_eq!(age_days(&transcript(c, 0)), 0);
    assert_eq!(age_days(&transcript(c, 1)), 28);
    assert_eq!(age_days(&transcript(c, 2)), 10);
    for (i, bytes) in before.iter().enumerate() {
        assert_eq!(&fs::read(transcript(c, i)).unwrap(), bytes);
    }

    // The list no longer marks it, and it moves to the top.
    let listed = cck(c, &cwd).env("CCK_LANG", "en").output().unwrap();
    let listed = String::from_utf8(listed.stdout).unwrap();
    let first = listed.lines().find(|l| l.contains("title")).unwrap();
    assert!(
        first.contains("title 0") && !first.contains('⌛'),
        "{listed}"
    );

    // Chinese output.
    let out = Command::new(env!("CARGO_BIN_EXE_cck"))
        .args(["sessions", "--renew", "00000001", "00000002"])
        .current_dir(&cwd)
        .env("CLAUDE_CONFIG_DIR", c)
        .env("XDG_DATA_HOME", c.join("xdg-data"))
        .env("PWD", &cwd)
        .env("CCK_LANG", "zh")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("已续期 2 个会话"));
}

#[test]
fn renew_with_a_filter_renews_only_the_matched_sessions() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = aged_fixture(&cwd);
    let c = config.path();

    let out = cck_plain(c, &cwd, &["--due", "--renew"]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Renewed 2 sessions"));
    assert_eq!(age_days(&transcript(c, 0)), 0);
    assert_eq!(age_days(&transcript(c, 1)), 0);
    // Not due: left as it was.
    assert_eq!(age_days(&transcript(c, 2)), 10);

    // Nothing is due any more.
    let out = cck_plain(c, &cwd, &["--due", "--renew"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("No sessions match"));
}

#[test]
fn renew_refuses_when_nothing_picks_the_sessions() {
    let cwd = tempfile::tempdir().unwrap();
    let cwd = cwd.path().canonicalize().unwrap();
    let config = aged_fixture(&cwd);
    let c = config.path();
    let ages = || {
        (0..3)
            .map(|i| age_days(&transcript(c, i)))
            .collect::<Vec<_>>()
    };
    assert_eq!(ages(), [40, 28, 10]);

    for args in [
        // Neither IDs nor a filter; -a alone picks nothing either.
        vec!["--renew"],
        vec!["-a", "--renew"],
        // IDs and filters together.
        vec!["--due", "--renew", "00000000"],
        // A typo among the IDs renews none of them.
        vec!["--renew", "00000000", "ffffffff"],
        // Other modes.
        vec!["--renew", "00000000", "--json"],
        vec!["--renew", "00000000", "--rename", "00000001", "x"],
        vec!["--due", "--renew", "-l"],
        vec!["--due", "--renew", "--search", "x"],
    ] {
        let out = cck_plain(c, &cwd, &args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert_eq!(ages(), [40, 28, 10], "{args:?}");
    }
}
