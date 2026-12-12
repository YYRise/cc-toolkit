//! `cck tasks`: background sessions (`claude --bg`) and the shell commands sessions run
//! in the background, in one finder. Enter opens (attach / follow the output), Ctrl-X
//! stops or removes, Ctrl-Y copies the command, Ctrl-R refreshes.

use super::fuzzy::{fit_preview, restyle_chars, strip_ansi, take_chars, truncate_chars};
use super::{hints, no_color_unset, project_label_of, prompt, range, theme, use_color};
use crate::claude::jobs::{self, Job};
use crate::claude::parse::summarize;
use crate::claude::resume::{self, claude_bin, shell_quote};
use crate::claude::running::live_registrations;
use crate::claude::shells::{self, Owner, Shell, Stopped};
use crate::i18n::{Lang, lang};
use crate::text::{human_duration, human_size, pad_right, truncate};
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local};
use ratatui::style::Style;
use ratatui::text::Line;
use rayon::prelude::*;
use skim::item::MatchedItem;
use skim::prelude::*;
use skim::tui::options::TuiLayout;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// How long a command gets to exit after SIGTERM before SIGKILL.
const GRACE: Duration = Duration::from_secs(3);
/// Output lines shown in a command's preview.
const TAIL_LINES: usize = 15;

/// Everything on screen, read fresh on every refresh.
struct Snapshot {
    jobs: Vec<Job>,
    shells: Vec<Shell>,
    /// Session id → title, for the sessions that own a command.
    titles: HashMap<String, String>,
}

impl Snapshot {
    fn load(config: &Path) -> Result<Snapshot> {
        let live = live_registrations(config);
        let jobs = jobs::load(config, &live);
        let shells = shells::find(&live, std::process::id() as i32)?;
        let mut owners: Vec<&str> = shells
            .iter()
            .filter_map(|s| match &s.owner {
                Owner::Session { session_id, .. } => Some(session_id.as_str()),
                Owner::Orphan => None,
            })
            .collect();
        owners.sort_unstable();
        owners.dedup();
        let titles = session_titles(config, &owners);
        Ok(Snapshot {
            jobs,
            shells,
            titles,
        })
    }

    fn is_empty(&self) -> bool {
        self.jobs.is_empty() && self.shells.is_empty()
    }

    fn counts(&self) -> String {
        lang().tasks_counts(self.jobs.len(), self.shells.len())
    }

    fn title_of(&self, shell: &Shell) -> Option<String> {
        match &shell.owner {
            Owner::Session { session_id, .. } => self.titles.get(session_id).cloned(),
            Owner::Orphan => None,
        }
    }
}

/// Titles of the given sessions, found in any project.
fn session_titles(config: &Path, ids: &[&str]) -> HashMap<String, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let Ok(projects) = std::fs::read_dir(config.join("projects")) else {
        return HashMap::new();
    };
    let dirs: Vec<PathBuf> = projects.flatten().map(|e| e.path()).collect();
    ids.par_iter()
        .filter_map(|&id| {
            let path = dirs
                .iter()
                .map(|d| d.join(format!("{id}.jsonl")))
                .find(|p| p.is_file())?;
            let summary = File::open(path)
                .and_then(|f| summarize(BufReader::with_capacity(256 * 1024, f)))
                .ok()?;
            Some((id.to_string(), summary.title()?.to_string()))
        })
        .collect()
}

/// A row's text with styled char ranges.
#[derive(Default, Clone)]
struct RowText {
    text: String,
    chars: usize,
    segs: Vec<(usize, usize, Style)>,
}

impl RowText {
    fn push(&mut self, s: &str, style: Style) {
        if !self.text.is_empty() {
            self.text.push_str("  ");
            self.chars += 2;
        }
        let start = self.chars;
        self.text.push_str(s);
        self.chars += s.chars().count();
        self.segs.push((start, self.chars, style));
    }

    /// For stdout: the text with SGR colors.
    fn ansi(&self) -> String {
        let chars: Vec<char> = self.text.chars().collect();
        let mut out = String::new();
        let mut pos = 0;
        for &(start, end, style) in &self.segs {
            out.extend(&chars[pos..start]);
            let sgr = theme::sgr(style);
            out += &sgr;
            out.extend(&chars[start..end]);
            if !sgr.is_empty() {
                out += "\x1b[0m";
            }
            pos = end;
        }
        out.extend(&chars[pos..]);
        out
    }

    fn line(&self, ctx: DisplayContext, color: bool) -> Line<'_> {
        let base = ctx.base_style;
        let mut line = ctx.to_line(Cow::Borrowed(&self.text));
        if color {
            for &(start, end, style) in &self.segs {
                line = restyle_chars(line, start, end, |st| {
                    if st == base { st.patch(style) } else { st }
                });
            }
        }
        take_chars(line, self.chars)
    }
}

fn state_label(l: Lang, job: &Job) -> String {
    state_word(l, &job.raw_state)
}

/// A state as written in `state.json` or the timeline, in the UI language.
fn state_word(l: Lang, raw: &str) -> String {
    match raw {
        "blocked" => l.job_blocked().into(),
        "working" => l.job_working().into(),
        "done" => l.job_done().into(),
        other => other.into(),
    }
}

/// `164315` → `164,315`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `● 阻塞  12-07 11:10  4595d5f2  name  detail`. `●` while its process runs, `○` after.
fn job_row(job: &Job) -> RowText {
    let l = lang();
    let mut row = RowText::default();
    let width = [l.job_blocked(), l.job_working(), l.job_done()]
        .iter()
        .map(|s| s.width())
        .max()
        .unwrap_or(0);
    let mark = if job.pid.is_some() { "●" } else { "○" };
    row.push(
        &format!("{mark} {}", pad_right(&state_label(l, job), width)),
        theme::job_state_style(job.state),
    );
    let time = job
        .updated
        .map(|t| t.format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| " ".repeat(11));
    row.push(&time, theme::seg_style(theme::Seg::Time));
    row.push(&job.id, theme::seg_style(theme::Seg::Id));
    row.push(&truncate(&job.name, 24), Style::default());
    if let Some(d) = job.detail.as_ref().or(job.needs.as_ref()) {
        row.push(&truncate(&one_line(d), 80), theme::note_style());
    }
    row
}

/// `● 运行  2h13m  51983  npm run dev  owner`.
fn shell_row(shell: &Shell, title: Option<&str>) -> RowText {
    let l = lang();
    let orphan = shell.owner == Owner::Orphan;
    let width = l.shell_running().width().max(l.shell_orphan().width());
    let label = if orphan {
        l.shell_orphan()
    } else {
        l.shell_running()
    };
    let mut row = RowText::default();
    row.push(
        &format!("● {}", pad_right(label, width)),
        theme::shell_style(orphan),
    );
    row.push(
        &format!("{:>6}", elapsed(shell.started)),
        theme::seg_style(theme::Seg::Time),
    );
    row.push(&shell.pid.to_string(), theme::seg_style(theme::Seg::Id));
    row.push(&truncate(&one_line(&shell.command), 40), Style::default());
    row.push(&owner_text(shell, title), theme::note_style());
    row
}

fn owner_text(shell: &Shell, title: Option<&str>) -> String {
    let l = lang();
    match (&shell.owner, title) {
        (Owner::Orphan, Some(t)) => format!("{} · {}", l.session_exited(), truncate(t, 30)),
        (Owner::Orphan, None) => l.session_exited().to_string(),
        (Owner::Session { .. }, Some(t)) => truncate(t, 40),
        (Owner::Session { name: Some(n), .. }, None) => n.clone(),
        (Owner::Session { pid, .. }, None) => format!("pid {pid}"),
    }
}

fn elapsed(started: Option<DateTime<Local>>) -> String {
    started
        .map(|t| human_duration((Local::now() - t).num_seconds().max(0) as u64))
        .unwrap_or_else(|| "?".into())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `cck tasks --list`.
fn print_list(snap: &Snapshot) {
    let l = lang();
    if snap.is_empty() {
        println!("{}", l.no_tasks());
        return;
    }
    let color = use_color();
    let render = |r: RowText| if color { r.ansi() } else { r.text };
    println!("{}", snap.counts());
    if !snap.jobs.is_empty() {
        println!("\n{}", l.group_jobs());
        for j in &snap.jobs {
            println!("  {}", render(job_row(j)));
        }
    }
    if !snap.shells.is_empty() {
        println!("\n{}", l.group_shells());
        for s in &snap.shells {
            println!("  {}", render(shell_row(s, snap.title_of(s).as_deref())));
        }
    }
}

struct GroupRow {
    label: &'static str,
    count: String,
    color: bool,
}

impl SkimItem for GroupRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Owned(format!("{}  {}", self.label, self.count))
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |_| {
            if self.color {
                theme::group_line(self.label, &self.count)
            } else {
                Line::from(format!("╭─ {}  {}", self.label, self.count))
            }
        })
    }
}

struct JobRow {
    job: Job,
    row: RowText,
    config: PathBuf,
    color: bool,
}

impl SkimItem for JobRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.row.text)
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |ctx| {
            with_tree(self.row.line(ctx, self.color), self.color)
        })
    }

    fn preview(&self, ctx: PreviewContext) -> ItemPreview {
        fit_preview(&job_preview(&self.job, &self.config), self.color, &ctx)
    }
}

struct ShellRow {
    shell: Shell,
    title: Option<String>,
    row: RowText,
    color: bool,
}

impl SkimItem for ShellRow {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.row.text)
    }

    fn display(&self, ctx: DisplayContext) -> Line<'_> {
        range::display(self, ctx, self.color, |ctx| {
            with_tree(self.row.line(ctx, self.color), self.color)
        })
    }

    fn preview(&self, ctx: PreviewContext) -> ItemPreview {
        fit_preview(
            &shell_preview(&self.shell, self.title.as_deref()),
            self.color,
            &ctx,
        )
    }
}

fn with_tree(mut line: Line<'_>, color: bool) -> Line<'_> {
    line.spans.insert(
        0,
        if color {
            theme::row_prefix()
        } else {
            "│ ".into()
        },
    );
    line
}

/// `label  value` lines with the label dimmed and padded to `width` columns.
struct Fields {
    out: String,
    width: usize,
}

impl Fields {
    fn new(title: &str) -> Fields {
        Fields {
            out: format!("\x1b[{}m{title}\x1b[0m\n\n", theme::PREVIEW.title),
            width: 0,
        }
    }

    fn width(mut self, labels: &[&str]) -> Fields {
        self.width = labels.iter().map(|s| s.width()).max().unwrap_or(0);
        self
    }

    fn field(&mut self, label: &str, value: &str) {
        self.out += &format!(
            "\x1b[{}m{}\x1b[0m  {value}\n",
            theme::PREVIEW.label,
            pad_right(label, self.width)
        );
    }

    fn rule(&mut self) {
        self.out += &format!(
            "\x1b[{}m────────────────────────────────────────\x1b[0m\n",
            theme::PREVIEW.label
        );
    }

    fn block(&mut self, label: &str, body: &str) {
        self.out += &format!("\x1b[{}m{label}\x1b[0m\n{body}\n\n", theme::PREVIEW.label);
    }
}

fn full_time(t: DateTime<Local>) -> String {
    t.format("%Y-%m-%d %H:%M").to_string()
}

fn job_preview(job: &Job, config: &Path) -> String {
    let l = lang();
    let mut f = Fields::new(&job.name).width(&[
        "ID",
        l.label_state(),
        l.label_process(),
        l.label_updated(),
        l.label_created(),
        l.label_dir(),
        "Token",
    ]);
    f.field("ID", &job.id);
    let state = format!(
        "{}{}\x1b[0m",
        theme::sgr(theme::job_state_style(job.state)),
        state_label(l, job)
    );
    f.field(l.label_state(), &state);
    f.field(
        l.label_process(),
        &job.pid
            .map_or_else(|| l.process_exited().to_string(), |p| l.process_alive(p)),
    );
    if let Some(t) = job.updated {
        f.field(l.label_updated(), &full_time(t));
    }
    if let Some(t) = job.created {
        f.field(l.label_created(), &full_time(t));
    }
    if let Some(d) = &job.cwd {
        f.field(l.label_dir(), &project_label_of(d));
    }
    if let Some(t) = job.tokens {
        f.field("Token", &thousands(t));
    }
    f.rule();
    if let Some(n) = &job.needs {
        f.block(l.label_needs(), n);
    }
    if let Some(r) = &job.suggested_reply {
        f.block(l.label_reply(), r);
    }
    if let Some(d) = &job.detail {
        f.block(l.label_progress(), d);
    }
    if let Some(i) = &job.intent {
        f.block(l.label_intent(), &truncate_chars(i, 1000));
    }
    let events = jobs::timeline(config, &job.id, 5);
    if !events.is_empty() {
        let lines = events
            .iter()
            .map(|e| {
                let at =
                    e.at.map(|t| t.format("%m-%d %H:%M").to_string())
                        .unwrap_or_default();
                let state = state_word(l, &e.state);
                format!(
                    "{at}  {state}  {}",
                    truncate_chars(&one_line(&e.detail), 200)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        f.block(l.label_timeline(), &lines);
    }
    f.out
}

fn shell_preview(shell: &Shell, title: Option<&str>) -> String {
    let l = lang();
    let mut f = Fields::new(&truncate_chars(&one_line(&shell.command), 200)).width(&[
        "PID",
        l.label_running_for(),
        l.label_session(),
        l.label_dir(),
        l.label_output(),
    ]);
    f.field("PID", &shell.pid.to_string());
    let since = shell
        .started
        .map(|t| format!("  ({})", full_time(t)))
        .unwrap_or_default();
    f.field(
        l.label_running_for(),
        &format!("{}{since}", elapsed(shell.started)),
    );
    let session = match &shell.owner {
        Owner::Orphan => format!("{} · {}", l.shell_orphan(), l.session_exited()),
        Owner::Session { pid, name, .. } => {
            let name = name
                .as_deref()
                .map(|n| format!("{n}, "))
                .unwrap_or_default();
            format!("{name}pid {pid}")
        }
    };
    f.field(l.label_session(), &session);
    if let Some(t) = title {
        f.field("", t);
    }
    if let Owner::Session { session_id, .. } = &shell.owner {
        f.field("", session_id);
    }
    if let Some(d) = &shell.cwd {
        f.field(l.label_dir(), &project_label_of(&d.to_string_lossy()));
    }
    if let Some(o) = &shell.output {
        let size = std::fs::metadata(o)
            .map(|m| human_size(m.len()))
            .unwrap_or_default();
        f.field(l.label_output(), &format!("{}  {size}", o.display()));
    }
    f.rule();
    if command_spans_lines(&shell.command) {
        f.block("$", &truncate_chars(&shell.command, 2000));
    }
    match shell.output.as_deref().and_then(|p| tail(p, TAIL_LINES)) {
        Some(out) => f.block(&l.output_tail(TAIL_LINES), &out),
        None => f.block(l.label_output(), l.no_output()),
    }
    f.out
}

fn command_spans_lines(cmd: &str) -> bool {
    cmd.contains('\n') || cmd.chars().count() > 200
}

/// The last `n` lines of a file, with terminal control sequences removed (only the
/// text after the last `\r` of a line is kept, as a terminal would show it).
fn tail(path: &Path, n: usize) -> Option<String> {
    const TAIL: u64 = 32 * 1024;
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = clean_output(&String::from_utf8_lossy(&buf));
    let mut lines: Vec<&str> = text.lines().collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(n);
    Some(lines[start..].join("\n"))
}

/// Drops escape sequences and control characters; keeps what follows the last `\r`.
fn clean_output(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split('\n') {
        let line = line.rsplit('\r').find(|p| !p.is_empty()).unwrap_or("");
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => {
                    // CSI: ESC [ params final(0x40..=0x7e); other escapes: one char.
                    if chars.peek() == Some(&'[') {
                        chars.next();
                        for c in chars.by_ref() {
                            if ('\x40'..='\x7e').contains(&c) {
                                break;
                            }
                        }
                    } else {
                        chars.next();
                    }
                }
                '\t' => out.push(c),
                c if c.is_control() => {}
                c => out.push(c),
            }
        }
        out.push('\n');
    }
    out.pop();
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Open,
    Stop,
    Copy,
    Refresh,
}

/// Ctrl-D and Ctrl-G stay skim's "quit", as in the session finder.
const KEY_BINDS: [(&str, Act); 3] = [
    ("ctrl-x", Act::Stop),
    ("ctrl-y", Act::Copy),
    ("ctrl-r", Act::Refresh),
];

fn act_of(event: &Event) -> Act {
    match event {
        Event::Action(Action::Accept(Some(key))) => KEY_BINDS
            .iter()
            .find(|(k, _)| k == key)
            .map_or(Act::Open, |&(_, a)| a),
        _ => Act::Open,
    }
}

/// A picked row.
enum Picked {
    Job(Job),
    Shell(Shell),
}

fn picked(m: &MatchedItem) -> Option<Picked> {
    if let Some(r) = m.downcast_item::<JobRow>() {
        return Some(Picked::Job(r.job.clone()));
    }
    m.downcast_item::<ShellRow>()
        .map(|r| Picked::Shell(r.shell.clone()))
}

pub fn run(config: PathBuf, list_only: bool) -> Result<()> {
    let l = lang();
    let mut snap = Snapshot::load(&config)?;
    if list_only {
        print_list(&snap);
        return Ok(());
    }
    let color = no_color_unset();
    let mut query = String::new();
    loop {
        if snap.is_empty() {
            println!("{}", l.no_tasks());
            return Ok(());
        }
        let items = rows(&snap, &config, color);
        let header = theme::header(l.tasks_scope(), &snap.counts(), l.tasks_keys());
        let mut builder = SkimOptionsBuilder::default();
        builder
            .multi(true)
            .no_sort(true)
            .layout(TuiLayout::Reverse)
            .height("100%")
            .prompt(theme::prompt(l.search_prompt()))
            .query(query.clone())
            .bind(
                KEY_BINDS
                    .iter()
                    .map(|(k, _)| format!("{k}:accept({k})"))
                    .chain(range::BINDS.iter().map(|b| b.to_string()))
                    .collect::<Vec<_>>(),
            )
            .header(if color { header } else { strip_ansi(&header) })
            .selector_icon(theme::POINTER)
            .multi_select_icon(theme::MARKER)
            .separator(theme::SEPARATOR)
            .color(if color { theme::SKIM_COLOR } else { "bw" })
            .preview("")
            .preview_window("right:50%:wrap");
        let mut options = builder.build().map_err(|e| anyhow!("skim options: {e}"))?;
        range::install(&mut options, &items);
        let counts = snap.counts();
        hints::install(&mut options, l.tasks_keys(), move |k| {
            let h = theme::header(l.tasks_scope(), &counts, k);
            if color { h } else { strip_ansi(&h) }
        });
        let (tx, rx): (SkimItemSender, SkimItemReceiver) = unbounded();
        tx.send(items).map_err(|e| anyhow!("skim send: {e}"))?;
        drop(tx);
        let output = Skim::run_with(options, Some(rx)).map_err(|e| anyhow!("skim: {e}"))?;
        if output.is_abort {
            return Ok(());
        }
        query = output.query.clone();
        let act = act_of(&output.final_event);
        match act {
            Act::Refresh => {}
            Act::Open | Act::Copy => {
                let Some(p) = output.current.as_ref().and_then(picked) else {
                    continue; // a group header
                };
                let Some(cmd) = open_command(&p) else {
                    println!("{}", l.no_output_to_follow());
                    if back_to_list()? {
                        continue;
                    }
                    return Ok(());
                };
                let shown = cmd.get_args().fold(
                    shell_quote(&cmd.get_program().to_string_lossy()),
                    |acc, a| format!("{acc} {}", shell_quote(&a.to_string_lossy())),
                );
                if act == Act::Copy {
                    if resume::copy_to_clipboard(&shown) {
                        println!("{}", l.copied(&shown));
                    } else {
                        println!("{}", l.no_clipboard(&shown));
                    }
                    return Ok(());
                }
                eprintln!("{}", l.running_cmd(&shown));
                let program = cmd.get_program().to_string_lossy().into_owned();
                let err = resume::exec(cmd);
                bail!("{}", l.exec_failed(&program, &err.to_string()));
            }
            Act::Stop => {
                let mut chosen = output.selected_items;
                if chosen.is_empty() {
                    chosen.extend(output.current);
                }
                let picks: Vec<Picked> = chosen.iter().filter_map(picked).collect();
                if picks.is_empty() {
                    continue;
                }
                if !confirm_and_stop(&picks)? || !back_to_list()? {
                    return Ok(());
                }
            }
        }
        snap = Snapshot::load(&config)?;
    }
}

/// Enter: attach to a background session, or follow a command's output.
fn open_command(p: &Picked) -> Option<Command> {
    match p {
        Picked::Job(j) => {
            let mut cmd = Command::new(claude_bin());
            cmd.args(["attach", &j.id]);
            Some(cmd)
        }
        Picked::Shell(s) => {
            let mut cmd = Command::new("tail");
            cmd.args(["-n", "200", "-f"]).arg(s.output.as_ref()?);
            Some(cmd)
        }
    }
}

/// Lists what Ctrl-X will do, asks, does it. False when stdin closed.
fn confirm_and_stop(picks: &[Picked]) -> Result<bool> {
    let l = lang();
    println!();
    println!("{}", l.will_act(picks.len()));
    for p in picks {
        match p {
            Picked::Job(j) => {
                let (verb, note) = if j.pid.is_some() {
                    (l.act_stop(), l.act_note_stop())
                } else {
                    (l.act_remove(), l.act_note_remove())
                };
                println!("  {verb}  {}  {}  {note}", j.id, truncate(&j.name, 40));
            }
            Picked::Shell(s) => println!(
                "  {}  pid {}  {}  {}",
                l.act_end(),
                s.pid,
                truncate(&one_line(&s.command), 50),
                l.act_note_end()
            ),
        }
    }
    let Some(answer) = prompt(l.confirm_act())? else {
        return Ok(false);
    };
    if !answer.trim().to_lowercase().starts_with('y') {
        println!("{}", l.cancelled());
        return Ok(true);
    }
    for p in picks {
        match p {
            Picked::Job(j) => {
                let verb = if j.pid.is_some() { "stop" } else { "rm" };
                let shown = format!("{} {verb} {}", claude_bin().to_string_lossy(), j.id);
                // `claude stop|rm` prints its own result.
                match Command::new(claude_bin()).args([verb, &j.id]).status() {
                    Ok(s) if s.success() => {}
                    Ok(s) => eprintln!("{}", l.cmd_failed(&shown, s.code())),
                    Err(e) => eprintln!(
                        "{}",
                        l.exec_failed(&claude_bin().to_string_lossy(), &e.to_string())
                    ),
                }
            }
            Picked::Shell(s) => {
                let cmd = truncate(&one_line(&s.command), 60);
                match shells::stop(s, GRACE) {
                    Ok(Stopped::Terminated) => println!("{}", l.shell_terminated(&cmd)),
                    Ok(Stopped::Killed) => println!("{}", l.shell_killed(&cmd)),
                    Ok(Stopped::Gone) => println!("{}", l.shell_gone(&cmd)),
                    Err(e) => eprintln!("{}", l.shell_stop_failed(&cmd, &e.to_string())),
                }
            }
        }
    }
    Ok(true)
}

/// "Enter: back to the list, q: quit". True to go back.
fn back_to_list() -> Result<bool> {
    Ok(match prompt(lang().return_prompt())? {
        None => false,
        Some(a) => !a.trim().eq_ignore_ascii_case("q"),
    })
}

fn rows(snap: &Snapshot, config: &Path, color: bool) -> Vec<Arc<dyn SkimItem>> {
    let l = lang();
    let mut rows: Vec<Arc<dyn SkimItem>> = Vec::new();
    if !snap.jobs.is_empty() {
        rows.push(Arc::new(GroupRow {
            label: l.group_jobs(),
            count: l.item_count(snap.jobs.len()),
            color,
        }));
        for j in &snap.jobs {
            rows.push(Arc::new(JobRow {
                row: job_row(j),
                job: j.clone(),
                config: config.to_path_buf(),
                color,
            }));
        }
    }
    if !snap.shells.is_empty() {
        rows.push(Arc::new(GroupRow {
            label: l.group_shells(),
            count: l.item_count(snap.shells.len()),
            color,
        }));
        for s in &snap.shells {
            let title = snap.title_of(s);
            rows.push(Arc::new(ShellRow {
                row: shell_row(s, title.as_deref()),
                shell: s.clone(),
                title,
                color,
            }));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_terminal_output() {
        assert_eq!(clean_output("\x1b[32mok\x1b[0m done"), "ok done");
        assert_eq!(clean_output("10%\r50%\r100%\nnext"), "100%\nnext");
        assert_eq!(clean_output("a\x07b\tc\x1b[2Kd"), "ab\tcd");
        assert_eq!(clean_output("line\r\n"), "line\n");
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.output");
        let text: String = (1..=100).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&p, text).unwrap();
        assert_eq!(tail(&p, 2).unwrap(), "line 99\nline 100");
        assert!(tail(&dir.path().join("missing"), 2).is_none());
    }

    #[test]
    fn rows_render_with_and_without_color() {
        let mut r = RowText::default();
        r.push("a", theme::shell_style(false));
        r.push("b", Style::default());
        assert_eq!(r.text, "a  b");
        assert_eq!(r.ansi(), "\x1b[1;32ma\x1b[0m  b");
    }

    #[test]
    fn formats_numbers_and_states() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(164315), "164,315");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(state_word(Lang::En, "blocked"), "blocked");
        assert_eq!(state_word(Lang::Zh, "working"), "工作中");
        assert_eq!(state_word(Lang::Zh, "paused"), "paused");
    }

    #[test]
    fn keys_map_to_actions() {
        let ev = |k: &str| Event::Action(Action::Accept(Some(k.to_string())));
        assert_eq!(act_of(&ev("ctrl-x")), Act::Stop);
        assert_eq!(act_of(&ev("ctrl-y")), Act::Copy);
        assert_eq!(act_of(&ev("ctrl-r")), Act::Refresh);
        assert_eq!(act_of(&Event::Action(Action::Accept(None))), Act::Open);
        assert!(KEY_BINDS.iter().all(|(k, _)| *k != "ctrl-d"));
    }
}
