//! End-to-end checks of going to sessions that run in tmux.
//!
//! Each test starts its own tmux server (`-L <name>`, no config file, a private
//! `TMUX_TMPDIR`) and kills it when done, so the user's own servers are never
//! touched. Clients are control-mode clients, which need no terminal. Without tmux
//! the tests pass without doing anything.
//!
//! cck runs with a `PATH` holding only `tmux` and `ps`: from a test it can reach
//! neither the clipboard nor a GUI terminal (`osascript`). It also runs in the C
//! locale, where tmux prints tabs and non-ASCII characters as `_` unless asked not
//! to.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const ID: &str = "0123abcd-0000-4000-8000-00000000beef";

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A tmux server of its own, killed on drop.
struct Tmux {
    tmux: PathBuf,
    name: String,
    /// `TMUX_TMPDIR`: short, as socket paths are limited to about 100 bytes.
    tmpdir: Arc<tempfile::TempDir>,
    /// The `PATH` cck gets: links to `tmux` and `ps` only.
    bin: Arc<tempfile::TempDir>,
    clients: Vec<Child>,
}

fn server_name() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        "cck-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

impl Tmux {
    fn start() -> Option<Tmux> {
        let Some(tmux) = find_on_path("tmux") else {
            eprintln!("tmux not found: skipped");
            return None;
        };
        let tmpdir = tempfile::Builder::new()
            .prefix("cck")
            .tempdir_in("/tmp")
            .unwrap();
        let bin = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&tmux, bin.path().join("tmux")).unwrap();
        let ps = find_on_path("ps").expect("ps");
        std::os::unix::fs::symlink(ps, bin.path().join("ps")).unwrap();
        Some(Tmux {
            tmux,
            name: server_name(),
            tmpdir: Arc::new(tmpdir),
            bin: Arc::new(bin),
            clients: Vec::new(),
        })
    }

    /// A second server with its socket next to this one's.
    fn sibling(&self) -> Tmux {
        Tmux {
            tmux: self.tmux.clone(),
            name: server_name(),
            tmpdir: self.tmpdir.clone(),
            bin: self.bin.clone(),
            clients: Vec::new(),
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.tmux);
        // -u: names as they are, whatever the locale.
        c.args(["-u", "-L", &self.name, "-f", "/dev/null"])
            .env("TMUX_TMPDIR", self.tmpdir.path())
            // The server keeps the environment it starts with: no rc files of the
            // user's shell in the windows it opens.
            .env("SHELL", "/bin/sh")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> String {
        let out = self.cmd().args(args).output().unwrap();
        assert!(
            out.status.success(),
            "tmux {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn format(&self, target: &str, format: &str) -> String {
        self.run(&["display-message", "-p", "-t", target, format])
    }

    fn socket(&self) -> String {
        self.run(&["display-message", "-p", "#{socket_path}"])
    }

    /// `$TMUX` as tmux sets it for the panes of this server.
    fn tmux_env(&self) -> String {
        format!(
            "{},{},0",
            self.socket(),
            self.run(&["display-message", "-p", "#{pid}"])
        )
    }

    /// Attaches a control-mode client to `session` and waits until the server lists it.
    fn attach(&mut self, session: &str) {
        let before = self.clients_list().lines().count();
        let child = self
            .cmd()
            .args(["-C", "attach-session", "-t", session])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.clients.push(child);
        wait_for(|| self.clients_list().lines().count() > before);
    }

    fn clients_list(&self) -> String {
        self.run(&[
            "list-clients",
            "-F",
            "#{session_name} #{window_index} #{pane_index}",
        ])
    }

    /// cck, isolated: its own config and data, this server's `TMUX_TMPDIR`, outside
    /// tmux and any GUI terminal.
    fn cck(&self, config: &Path, cwd: &Path, data: &Path) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cck"));
        c.current_dir(cwd)
            .env("PWD", cwd)
            .env("CLAUDE_CONFIG_DIR", config)
            .env("XDG_DATA_HOME", data)
            .env("PATH", self.bin.path())
            .env("TMUX_TMPDIR", self.tmpdir.path())
            .env("CCK_LANG", "en")
            .env("LC_ALL", "C")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("TERM_PROGRAM")
            .env_remove("CLAUDECODE")
            .env_remove("CCK_CLAUDE")
            .stdin(Stdio::null());
        c
    }
}

impl Drop for Tmux {
    fn drop(&mut self) {
        let _ = self.cmd().arg("kill-server").output();
        for c in &mut self.clients {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn wait_for(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A config dir holding session [`ID`], recorded as run in `dir`, and (with `pid`)
/// registered as running in process `pid`.
fn config(dir: &Path, pid: Option<&str>) -> tempfile::TempDir {
    let config = tempfile::tempdir().unwrap();
    let encoded: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let project = config.path().join("projects").join(encoded);
    fs::create_dir_all(&project).unwrap();
    let cwd = serde_json::to_string(&dir.to_string_lossy()).unwrap();
    fs::write(
        project.join(format!("{ID}.jsonl")),
        format!(
            "{{\"type\":\"ai-title\",\"aiTitle\":\"tmux test\"}}\n\
             {{\"type\":\"user\",\"cwd\":{cwd},\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n"
        ),
    )
    .unwrap();
    if let Some(pid) = pid {
        let sessions = config.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(
            sessions.join(format!("{pid}.json")),
            format!(r#"{{"pid":{pid},"sessionId":"{ID}"}}"#),
        )
        .unwrap();
    }
    config
}

fn text(out: &Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    (dir, path)
}

#[test]
fn switches_the_client_that_shows_the_session() {
    let Some(mut t) = Tmux::start() else { return };
    // The session runs in window 0; the client looks at window 1.
    t.run(&[
        "new-session",
        "-d",
        "-s",
        "wörk 工作",
        "-x",
        "80",
        "-y",
        "24",
        "sleep 600",
    ]);
    t.run(&["new-window", "-t", "wörk 工作:", "sleep 601"]);
    let pid = t.format("wörk 工作:0", "#{pane_pid}");
    t.run(&["new-session", "-d", "-s", "other", "sleep 602"]);
    t.attach("wörk 工作");
    assert_eq!(t.clients_list(), "wörk 工作 1 0");

    let (_d, dir) = canonical_tempdir();
    let config = config(&dir, Some(&pid));
    let data = tempfile::tempdir().unwrap();
    let out = t
        .cck(config.path(), &dir, data.path())
        .args(["s", "--open", ID])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("tmux pane (session wörk 工作, window 0)"),
        "{}",
        text(&out)
    );
    assert_eq!(t.clients_list(), "wörk 工作 0 0");
}

#[test]
fn inside_tmux_switches_cck_s_own_client() {
    let Some(mut t) = Tmux::start() else { return };
    t.run(&["new-session", "-d", "-s", "home", "sleep 600"]);
    let own_pane = t.format("home:0", "#{pane_id}");
    t.run(&["new-session", "-d", "-s", "work", "sleep 601"]);
    t.run(&["split-window", "-t", "work:0", "sleep 602"]);
    // The session runs in the first pane; the second is active.
    let pid = t.format("work:0.0", "#{pane_pid}");
    t.attach("home");

    let (_d, dir) = canonical_tempdir();
    let config = config(&dir, Some(&pid));
    let data = tempfile::tempdir().unwrap();
    let out = t
        .cck(config.path(), &dir, data.path())
        .env("TMUX", t.tmux_env())
        .env("TMUX_PANE", &own_pane)
        .args(["s", "--open", ID])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(t.clients_list(), "work 0 0");
}

#[test]
fn a_session_no_client_shows_gets_the_attach_command() {
    let Some(t) = Tmux::start() else { return };
    t.run(&["new-session", "-d", "-s", "lonely", "sleep 600"]);
    t.run(&["new-window", "-t", "lonely:", "sleep 601"]);
    let pid = t.format("lonely:0", "#{pane_pid}");

    let (_d, dir) = canonical_tempdir();
    let config = config(&dir, Some(&pid));
    let data = tempfile::tempdir().unwrap();
    let out = t
        .cck(config.path(), &dir, data.path())
        .args(["s", "--open", ID])
        .output()
        .unwrap();
    // Neither tmux nor iTerm around cck, and no clipboard tool: the command is shown.
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let session = t.format("lonely:", "#{session_id}");
    assert!(
        stdout.contains(&format!(
            "tmux -S {} attach-session -t '{session}'",
            t.socket()
        )),
        "{}",
        text(&out)
    );
    // Attaching lands on the session's pane.
    assert_eq!(t.format("lonely:", "#{window_index}"), "0");
}

#[test]
fn another_server_without_a_client_is_not_nested() {
    let Some(t) = Tmux::start() else { return };
    let cck_server = t.sibling();
    t.run(&["new-session", "-d", "-s", "work", "sleep 600"]);
    let pid = t.format("work:0", "#{pane_pid}");
    cck_server.run(&["new-session", "-d", "-s", "home", "sleep 601"]);
    let own_pane = cck_server.format("home:0", "#{pane_id}");

    let (_d, dir) = canonical_tempdir();
    let config = config(&dir, Some(&pid));
    let data = tempfile::tempdir().unwrap();
    let out = cck_server
        .cck(config.path(), &dir, data.path())
        .env("TMUX", cck_server.tmux_env())
        .env("TMUX_PANE", &own_pane)
        .args(["s", "--open", ID])
        .output()
        .unwrap();
    // `--open` fails, naming the command to run outside tmux.
    assert!(!out.status.success(), "{}", text(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("attach-session"), "{}", text(&out));
    assert!(stderr.contains("outside tmux"), "{}", text(&out));
}

#[test]
fn new_tabs_inside_tmux_are_windows_of_cck_s_session() {
    let Some(t) = Tmux::start() else { return };
    t.run(&["new-session", "-d", "-s", "home", "sleep 600"]);
    let own_pane = t.format("home:0", "#{pane_id}");

    // A stand-in for `claude` that records where it ran and with what.
    let (_s, scripts) = canonical_tempdir();
    let marker = scripts.join("ran");
    let fake = scripts.join("claude");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$(pwd -P)\" \"$@\" > '{0}.tmp' && /bin/mv '{0}.tmp' '{0}'\n",
            marker.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The session ran in `project`, whose name tmux would read as formats if it
    // came to `new-window -c`; cck is started elsewhere.
    let (_p, parent) = canonical_tempdir();
    let project = parent.join("my app #{session_name} #(true)");
    fs::create_dir(&project).unwrap();
    let config = config(&project, None);
    let (_h, here) = canonical_tempdir();
    let data = tempfile::tempdir().unwrap();
    let out = t
        .cck(config.path(), &here, data.path())
        .env("TMUX", t.tmux_env())
        .env("TMUX_PANE", &own_pane)
        .env("CCK_CLAUDE", &fake)
        .args(["s", "--open", ID])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("Running in a new tmux window"),
        "{}",
        text(&out)
    );
    wait_for(|| marker.exists());
    let ran = fs::read_to_string(&marker).unwrap();
    assert_eq!(ran, format!("{}\n--resume\n{ID}\n", project.display()));
    // The window opened in cck's session and stays after the command.
    assert_eq!(
        t.run(&["list-windows", "-t", "home", "-F", "#{window_index}"]),
        "0\n1"
    );
}

/// A config dir holding one session per title, all recorded as run in `dir`.
fn config_titled(dir: &Path, titles: &[&str]) -> tempfile::TempDir {
    let config = tempfile::tempdir().unwrap();
    let encoded: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let project = config.path().join("projects").join(encoded);
    fs::create_dir_all(&project).unwrap();
    let cwd = serde_json::to_string(&dir.to_string_lossy()).unwrap();
    for (i, title) in titles.iter().enumerate() {
        fs::write(
            project.join(format!("0123abcd-0000-4000-8000-0000000000{i:02}.jsonl")),
            format!(
                "{{\"type\":\"ai-title\",\"aiTitle\":\"{title}\"}}\n\
                 {{\"type\":\"user\",\"cwd\":{cwd},\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n"
            ),
        )
        .unwrap();
    }
    config
}

impl Tmux {
    fn screen(&self, target: &str) -> String {
        self.run(&["capture-pane", "-p", "-t", target])
    }

    fn keys(&self, target: &str, keys: &[&str]) {
        let mut args = vec!["send-keys", "-t", target];
        args.extend_from_slice(keys);
        self.run(&args);
    }

    /// Waits for `want` to be on the screen of `target`, and returns the screen.
    fn wait_screen(&self, target: &str, what: &str, want: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        loop {
            let s = self.screen(target);
            if want(&s) {
                return s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out waiting for {what}; screen:\n{s}"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// The line the cursor (▶) is on, without the preview pane to its right.
fn cursor_line(screen: &str) -> String {
    screen
        .lines()
        .find(|l| l.contains('▶'))
        .unwrap_or("")
        .chars()
        .take(40)
        .collect()
}

/// The help page opens with F1, ? (only with nothing typed) and Ctrl-H, and q
/// brings the list back as it was; Backspace still deletes.
#[test]
fn help_page_opens_and_returns_to_the_list_as_it_was() {
    let Some(t) = Tmux::start() else { return };
    let (_p, project) = canonical_tempdir();
    let config = config_titled(&project, &["alpha one", "beta two", "gamma three"]);
    let data = tempfile::tempdir().unwrap();
    let cck = t.cck(config.path(), &project, data.path());
    let envs: String = cck
        .get_envs()
        .filter_map(|(k, v)| Some(format!("{}='{}' ", k.to_str()?, v?.to_str()?)))
        .collect();
    let shell = format!(
        "cd '{}' && env -i TERM=xterm-256color {envs} '{}' s",
        project.display(),
        env!("CARGO_BIN_EXE_cck")
    );
    t.run(&[
        "new-session",
        "-d",
        "-s",
        "ui",
        "-x",
        "110",
        "-y",
        "30",
        &shell,
    ]);
    let list = |s: &str| s.contains("Enter resume") && s.contains("alpha one");
    t.wait_screen("ui", "the list", list);
    let on_help = |s: &str| s.contains("scroll") && s.contains("Search and filter");
    let on_list = |s: &str| list(s) && !on_help(s);
    // The list, whatever the query matches.
    let on_finder = |s: &str| s.contains("Enter resume") && !on_help(s);

    // Move the cursor off the first row and type a query that keeps all three.
    t.keys("ui", &["Down"]);
    let before = t.wait_screen("ui", "cursor moved", |s| !cursor_line(s).is_empty());
    let cursor = cursor_line(&before);

    // F1, q: the same list and cursor.
    t.keys("ui", &["F1"]);
    t.wait_screen("ui", "help page (F1)", on_help);
    t.keys("ui", &["q"]);
    // The cursor is put back a moment after the list is drawn.
    t.wait_screen("ui", "cursor back on its row", |s| {
        on_list(s) && cursor_line(s) == cursor
    });

    // ? with an empty search box opens it; Esc leaves.
    t.keys("ui", &["?"]);
    t.wait_screen("ui", "help page (?)", on_help);
    t.keys("ui", &["Escape"]);
    t.wait_screen("ui", "list after ?", on_list);

    // With text typed, ? is a character of the query.
    t.keys("ui", &["a", "?"]);
    let typed = t.wait_screen("ui", "query a?", |s| s.contains("a?"));
    assert!(!on_help(&typed), "{typed}");
    // The query survives a visit to the help page.
    t.keys("ui", &["F1"]);
    t.wait_screen("ui", "help page (F1, query)", on_help);
    t.keys("ui", &["q"]);
    t.wait_screen("ui", "list with query", |s| {
        on_finder(s) && s.contains("a?")
    });

    // Backspace deletes a character; Ctrl-H opens the help page.
    t.keys("ui", &["BSpace"]);
    let deleted = t.wait_screen("ui", "query a", |s| {
        on_finder(s) && s.contains("❯ a") && !s.contains("a?")
    });
    assert!(!on_help(&deleted));
    t.keys("ui", &["C-h"]);
    t.wait_screen("ui", "help page (Ctrl-H)", on_help);
    t.keys("ui", &["q"]);
    t.wait_screen("ui", "list after Ctrl-H", |s| {
        on_finder(s) && s.contains("❯ a")
    });

    // The mode (titles / message text) stays too: Ctrl-T shows as "titles" in the
    // message text mode.
    t.keys("ui", &["C-u", "C-t"]);
    t.wait_screen("ui", "message text mode", |s| s.contains("Ctrl-T titles"));
    t.keys("ui", &["F1"]);
    t.wait_screen("ui", "help page (text mode)", on_help);
    t.keys("ui", &["q"]);
    t.wait_screen("ui", "text mode after help", |s| {
        on_finder(s) && s.contains("Ctrl-T titles")
    });
}
