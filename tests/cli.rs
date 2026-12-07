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
