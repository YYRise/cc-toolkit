//! UI language: Chinese or English, following the system locale.
//!
//! Detection order: `--lang` > `CCK_LANG` > `LC_ALL` > `LC_MESSAGES` > `LANG`,
//! then on macOS the first entry of `AppleLanguages`. Anything starting with `zh` is
//! Chinese; everything else (including unset) is English.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// The UI language for this process, detected once on first use.
pub fn lang() -> Lang {
    *LANG.get_or_init(detect)
}

/// Fixes the language before first use: `explicit` (from `--lang`) wins over detection.
pub fn init(explicit: Option<Lang>) -> Lang {
    *LANG.get_or_init(|| explicit.unwrap_or_else(detect))
}

impl Lang {
    /// Parses the `--lang` value: exactly `zh` or `en`.
    pub fn from_flag(value: &str) -> Option<Lang> {
        match value {
            "zh" => Some(Lang::Zh),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

fn detect() -> Lang {
    for var in ["CCK_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(var)
            && let Some(lang) = parse_locale(&value)
        {
            return lang;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(lang) = macos_preferred_language() {
        return lang;
    }
    Lang::En
}

/// Maps a locale string such as `zh_CN.UTF-8`, `en_US` or `zh-Hans` to a language.
/// Returns `None` for values that say nothing about language (empty, `C`, `POSIX`),
/// so detection falls through to the next source.
pub fn parse_locale(value: &str) -> Option<Lang> {
    let v = value.trim();
    if v.is_empty()
        || v.eq_ignore_ascii_case("C")
        || v.eq_ignore_ascii_case("POSIX")
        || v.starts_with("C.")
    {
        return None;
    }
    if v.to_ascii_lowercase().starts_with("zh") {
        Some(Lang::Zh)
    } else {
        Some(Lang::En)
    }
}

#[cfg(target_os = "macos")]
fn macos_preferred_language() -> Option<Lang> {
    let out = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()?;
    // Output looks like: (\n    "zh-Hans-CN",\n    "en-CN"\n)
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.split('"').nth(1)?;
    parse_locale(first)
}

/// All user-facing text. One method per message keeps call sites type-checked
/// and lets messages with parameters be formatted per language.
impl Lang {
    fn pick(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Lang::Zh => zh,
            Lang::En => en,
        }
    }

    pub fn running(self) -> &'static str {
        self.pick("运行中", "running")
    }
    pub fn no_content(self) -> &'static str {
        self.pick("（无内容）", "(empty)")
    }
    pub fn all_projects(self) -> &'static str {
        self.pick("所有项目", "All projects")
    }
    pub fn desktop_scratch(self) -> &'static str {
        self.pick("[桌面临时]", "[desktop scratch]")
    }
    pub fn col_modified(self) -> &'static str {
        self.pick("修改时间", "Modified")
    }
    pub fn col_size(self) -> &'static str {
        self.pick("大小", "Size")
    }
    pub fn col_title(self) -> &'static str {
        self.pick("标题", "Title")
    }

    pub fn no_sessions_here(self, dir: &str) -> String {
        match self {
            Lang::Zh => format!(
                "当前目录没有 Claude Code 会话记录：{dir}\n可以用 --all-projects 查看所有项目。"
            ),
            Lang::En => format!(
                "No Claude Code sessions for this directory: {dir}\nUse --all-projects to list every project."
            ),
        }
    }
    pub fn session_count(self, count: usize) -> String {
        match self {
            Lang::Zh => format!("{count} 个会话"),
            Lang::En => format!("{count} session{}", plural(count)),
        }
    }
    pub fn group_header(self, project: &str, count: usize) -> String {
        match self {
            Lang::Zh => format!("── {project} · {count} 个会话 ──"),
            Lang::En => format!("── {project} · {count} session{} ──", plural(count)),
        }
    }
    /// Session and project counts, for the finder header.
    pub fn list_counts(self, sessions: usize, projects: usize, all: bool) -> String {
        match (self, all) {
            (Lang::Zh, true) => format!("共 {sessions} 个会话，{projects} 个项目"),
            (Lang::Zh, false) => format!("共 {sessions} 个会话"),
            (Lang::En, true) => format!(
                "{sessions} session{} in {projects} project{}",
                plural(sessions),
                plural(projects)
            ),
            (Lang::En, false) => format!("{sessions} session{}", plural(sessions)),
        }
    }
    /// Counts plus the sort order, for the plain list and the menu.
    pub fn favorites_group(self) -> &'static str {
        self.pick("★ 收藏", "★ Favorites")
    }
    pub fn invalid_when(self, v: &str) -> String {
        match self {
            Lang::Zh => {
                format!("无法识别的时间 '{v}'：用 <N>h、<N>d、<N>w（如 3d）或日期 YYYY-MM-DD")
            }
            Lang::En => {
                format!("invalid time '{v}': use <N>h, <N>d, <N>w (e.g. 3d) or a date YYYY-MM-DD")
            }
        }
    }
    /// Label before the active filters in the finder header and the list summary.
    pub fn active_filters_label(self) -> &'static str {
        self.pick("过滤", "filter")
    }
    pub fn filter_project(self, v: &str) -> String {
        self.pick("项目", "project").to_string() + ": " + v
    }
    pub fn filter_branch(self, v: &str) -> String {
        self.pick("分支", "branch").to_string() + ": " + v
    }
    pub fn filter_since(self, v: &str) -> String {
        self.pick("自 ", "since ").to_string() + v
    }
    pub fn filter_before(self, v: &str) -> String {
        self.pick("早于 ", "before ").to_string() + v
    }
    pub fn filter_fav(self) -> &'static str {
        self.pick("收藏", "favorites")
    }
    pub fn filter_running(self) -> &'static str {
        self.pick("运行中", "running")
    }
    pub fn filter_due(self) -> &'static str {
        self.pick("即将清理", "due for cleanup")
    }
    pub fn no_sessions_match(self) -> &'static str {
        self.pick("没有符合过滤条件的会话", "No sessions match the filters")
    }
    pub fn preview_favorite(self) -> &'static str {
        self.pick("收藏", "Favorite")
    }
    /// When Claude Code's cleanup may delete a session, estimated from its last change.
    pub fn cleanup_expiry(self, days: i64, period: u64) -> String {
        match (self, days > 0) {
            (Lang::Zh, true) => format!(
                "约 {days} 天后会被 Claude Code 自动清理（cleanupPeriodDays = {period}，按最后修改时间估算）"
            ),
            (Lang::Zh, false) => {
                format!("已超过 {period} 天没有活动，下次 Claude Code 自动清理时可能被删除")
            }
            (Lang::En, true) => format!(
                "Claude Code's cleanup may delete it in about {days} day{} (cleanupPeriodDays = {period}, from its last change)",
                plural(days.unsigned_abs() as usize)
            ),
            (Lang::En, false) => {
                format!("Idle for over {period} days: Claude Code's next cleanup may delete it")
            }
        }
    }
    /// Preview label of the line above.
    pub fn preview_cleanup(self) -> &'static str {
        self.pick("清理", "Cleanup")
    }
    /// After the title of a session that Claude Code's cleanup may delete soon.
    pub fn expiry_mark(self, days: i64) -> String {
        match (self, days > 0) {
            (Lang::Zh, true) => format!("⌛{days}天"),
            (Lang::Zh, false) => "⌛到期".to_string(),
            (Lang::En, true) => format!("⌛{days}d"),
            (Lang::En, false) => "⌛due".to_string(),
        }
    }
    pub fn export_session(self) -> &'static str {
        self.pick("会话", "Session")
    }
    pub fn export_started(self) -> &'static str {
        self.pick("开始", "Started")
    }
    pub fn export_resume(self) -> &'static str {
        self.pick("恢复", "Resume")
    }
    pub fn export_exported(self) -> &'static str {
        self.pick("导出", "Exported")
    }
    pub fn export_user(self) -> &'static str {
        self.pick("用户", "User")
    }
    pub fn export_summary(self) -> &'static str {
        self.pick(
            "之前对话的摘要（Claude Code 压缩上下文时写的）",
            "Summary of the earlier conversation (written by Claude Code when it compacted it)",
        )
    }
    pub fn exported(self, n: usize, dir: &str) -> String {
        match self {
            Lang::Zh => format!("已导出 {n} 个会话到 {dir}"),
            Lang::En => format!("Exported {n} session{} to {dir}", plural(n)),
        }
    }
    pub fn export_gitignore(self) -> &'static str {
        self.pick(
            "导出的对话可能含密钥等敏感内容：目录里放了 .gitignore，git 不会提交它们；要提交就删掉这个文件",
            "Conversations may hold secrets: a .gitignore in the folder keeps them out of git; delete it to commit them",
        )
    }
    pub fn export_failed(self, id: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("导出 {id} 失败：{err}"),
            Lang::En => format!("Could not export {id}: {err}"),
        }
    }
    pub fn keep_longer_hint(self) -> &'static str {
        self.pick(
            "想长期保留：在 ~/.claude/settings.json 里把 cleanupPeriodDays 调大，如 3650",
            "To keep sessions longer, raise cleanupPeriodDays in ~/.claude/settings.json, e.g. 3650",
        )
    }
    pub fn deleting_favorites(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("注意：其中 {n} 个是收藏的会话（标 ★）"),
            Lang::En => format!(
                "Note: {n} of them {} favorite{} (marked ★)",
                if n == 1 { "is a" } else { "are" },
                plural(n)
            ),
        }
    }
    /// In the delete list when the favorites file cannot be read.
    pub fn favorites_unknown(self, path: &str) -> String {
        match self {
            Lang::Zh => format!("注意：收藏文件读不了（{path}），收藏状态不明，所以要输入数量确认"),
            Lang::En => format!(
                "Note: the favorites file cannot be read ({path}); with favorites unknown, you are asked for the count"
            ),
        }
    }
    pub fn favorites_save_failed(self, err: &str) -> String {
        match self {
            Lang::Zh => format!("收藏没有保存：{err}"),
            Lang::En => format!("Favorites not saved: {err}"),
        }
    }
    pub fn favorites_unreadable(self, path: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("读不了收藏文件 {path}（{err}），这次不显示收藏；文件不会被改动"),
            Lang::En => format!(
                "Cannot read the favorites file {path} ({err}); favorites are not shown and the file is left untouched"
            ),
        }
    }
    pub fn usage(self, size: &str) -> String {
        match self {
            Lang::Zh => format!("占用 {size}"),
            Lang::En => format!("{size} on disk"),
        }
    }
    pub fn sort_label(self, sort: crate::ui::Sort) -> &'static str {
        match sort {
            crate::ui::Sort::Time => self.pick("按时间排序", "by time"),
            crate::ui::Sort::Size => self.pick("按大小排序", "by size"),
        }
    }
    pub fn list_summary(self, sessions: usize, projects: usize, all: bool) -> String {
        let order = match (self, all) {
            (Lang::Zh, true) => "（按项目分组，最近活跃的项目在前）",
            (Lang::Zh, false) => "（按最近修改排序）",
            (Lang::En, true) => " (grouped by project, most recently active first)",
            (Lang::En, false) => " (most recently modified first)",
        };
        format!("{}{order}", self.list_counts(sessions, projects, all))
    }
}

/// Interactive UI text.
impl Lang {
    pub fn search_prompt(self) -> &'static str {
        self.pick("搜索", "search")
    }
    pub fn content_prompt(self) -> &'static str {
        self.pick("搜内容", "content")
    }
    /// Key help, one line of the keys in common use. `content` is true in full-text
    /// mode, where Ctrl-T goes back to titles. The rest is on the help page.
    pub fn fuzzy_keys(self, content: bool) -> &'static str {
        match (self, content) {
            (Lang::Zh, false) => {
                "Enter 恢复  Ctrl-V 新标签  Ctrl-T 搜内容  Ctrl-O 收藏  Ctrl-R 改名  Tab 多选  Ctrl-X 删除  ?/F1 帮助  Esc 退出"
            }
            (Lang::Zh, true) => {
                "Enter 恢复  Ctrl-V 新标签  Ctrl-T 搜标题  Ctrl-O 收藏  Ctrl-R 改名  Tab 多选  Ctrl-X 删除  ?/F1 帮助  Esc 退出"
            }
            (Lang::En, false) => {
                "Enter resume  Ctrl-V tab  Ctrl-T text  Ctrl-O fav  Ctrl-R rename  Tab select  Ctrl-X delete  ?/F1 help  Esc quit"
            }
            (Lang::En, true) => {
                "Enter resume  Ctrl-V tab  Ctrl-T titles  Ctrl-O fav  Ctrl-R rename  Tab select  Ctrl-X delete  ?/F1 help  Esc quit"
            }
        }
    }
    /// The full-screen help page of the finder. `## ` starts a group; a line of keys
    /// is `  Key  text`, the text running on under itself when wrapped.
    pub fn help_page(self) -> &'static str {
        match self {
            Lang::Zh => HELP_PAGE_ZH,
            Lang::En => HELP_PAGE_EN,
        }
    }
    pub fn indexing(self) -> &'static str {
        self.pick("正在读取全部对话…", "Reading all conversations…")
    }
    pub fn content_scope(self, messages: usize) -> String {
        match self {
            Lang::Zh => format!("{messages} 条消息"),
            Lang::En => format!("{messages} message{}", plural(messages)),
        }
    }
    pub fn preview_message(self) -> &'static str {
        self.pick("命中的消息", "Matched message")
    }
    pub fn resuming(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("恢复会话：{cmd}"),
            Lang::En => format!("Resuming: {cmd}"),
        }
    }
    pub fn dir_missing(self, dir: &str) -> String {
        match self {
            Lang::Zh => format!("原目录已不存在：{dir}，改在当前目录恢复"),
            Lang::En => format!("The session's directory is gone: {dir}; resuming from here"),
        }
    }
    pub fn exec_failed(self, bin: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("无法运行 {bin}：{err}"),
            Lang::En => format!("Cannot run {bin}: {err}"),
        }
    }
    pub fn copied(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("已复制到剪贴板：{cmd}"),
            Lang::En => format!("Copied to the clipboard: {cmd}"),
        }
    }
    pub fn no_clipboard(self, cmd: &str) -> String {
        match self {
            Lang::Zh => {
                format!("没有找到剪贴板工具（pbcopy / wl-copy / xclip / xsel），命令如下：\n{cmd}")
            }
            Lang::En => format!(
                "No clipboard tool found (pbcopy / wl-copy / xclip / xsel). The command:\n{cmd}"
            ),
        }
    }
    /// `place`: [`Lang::iterm_tab`], [`Lang::terminal_tab`] or [`Lang::tmux_pane`].
    pub fn switched_to(self, place: &str) -> String {
        match self {
            Lang::Zh => format!("会话正在运行，已切换到它所在的 {place}"),
            Lang::En => format!("The session is running; switched to its {place}"),
        }
    }
    pub fn iterm_tab(self) -> &'static str {
        self.pick("iTerm 标签", "iTerm tab")
    }
    pub fn terminal_tab(self) -> &'static str {
        self.pick("Terminal 标签", "Terminal tab")
    }
    pub fn tmux_pane(self, session: &str, window: &str) -> String {
        match self {
            Lang::Zh => format!("tmux 窗格（会话 {session} · 窗口 {window}）"),
            Lang::En => format!("tmux pane (session {session}, window {window})"),
        }
    }
    pub fn tmux_window(self) -> &'static str {
        self.pick("tmux 窗口", "tmux window")
    }
    pub fn running_unreachable(self, pid: i64, tty: Option<&str>) -> String {
        match (self, tty) {
            (Lang::Zh, Some(t)) => {
                format!("会话正在运行（pid {pid}，终端 {t}），但没有找到它所在的标签或 tmux 窗格")
            }
            (Lang::Zh, None) => format!("会话正在运行（pid {pid}），但没有找到它的终端"),
            (Lang::En, Some(t)) => format!(
                "The session is running (pid {pid}, terminal {t}), but no tab or tmux pane has it"
            ),
            (Lang::En, None) => {
                format!("The session is running (pid {pid}), but its terminal was not found")
            }
        }
    }
    /// The session runs in tmux, in a server whose socket cck did not find.
    pub fn tmux_lost(self, pid: i64, tty: Option<&str>) -> String {
        let t = tty.unwrap_or("?");
        match self {
            Lang::Zh => format!(
                "会话在 tmux 里运行（pid {pid}，终端 {t}），但连不上它所在的 tmux 服务器\
                 （可能用 -S 把 socket 放在了别处）"
            ),
            Lang::En => format!(
                "The session runs in tmux (pid {pid}, terminal {t}), but cck cannot reach its \
                 tmux server (perhaps one started with -S and a socket elsewhere)"
            ),
        }
    }
    /// The session runs in a tmux session that no terminal shows, and cck runs inside
    /// tmux.
    pub fn tmux_elsewhere(self, cmd: &str, copied: bool) -> String {
        match (self, copied) {
            (Lang::Zh, true) => format!(
                "没有终端在显示会话所在的 tmux 会话；在 tmux 里接入会嵌套。\
                 命令已复制到剪贴板，请在 tmux 外运行：\n{cmd}"
            ),
            (Lang::Zh, false) => format!(
                "没有终端在显示会话所在的 tmux 会话；在 tmux 里接入会嵌套。\
                 请在 tmux 外运行：\n{cmd}"
            ),
            (Lang::En, true) => format!(
                "No terminal shows the tmux session it runs in, and attaching from inside \
                 tmux would nest. The command is on the clipboard; run it outside tmux:\n{cmd}"
            ),
            (Lang::En, false) => format!(
                "No terminal shows the tmux session it runs in, and attaching from inside \
                 tmux would nest. Run this outside tmux:\n{cmd}"
            ),
        }
    }
    pub fn resume_anyway_prompt(self) -> &'static str {
        self.pick(
            "仍要在这里恢复吗？两个进程会同时写这个会话 [y/N] ",
            "Resume it here anyway? Two processes would write the same session [y/N] ",
        )
    }
    pub fn attaching(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("会话在后台运行，接入：{cmd}"),
            Lang::En => format!("The session runs in the background; attaching: {cmd}"),
        }
    }
    pub fn attaching_tmux(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("会话在 tmux 里运行，没有终端在显示它，接入：{cmd}"),
            Lang::En => {
                format!("The session runs in tmux and no terminal shows it; attaching: {cmd}")
            }
        }
    }
    /// `place`: [`Lang::iterm_tab`] or [`Lang::tmux_window`].
    pub fn opened_in(self, place: &str, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("已在新的 {place}中运行：{cmd}"),
            Lang::En => format!("Running in a new {place}: {cmd}"),
        }
    }
    pub fn no_new_tab(self, cmd: &str, copied: bool) -> String {
        match (self, copied) {
            (Lang::Zh, true) => {
                format!("不在 iTerm 或 tmux 中，没法打开新标签。命令已复制到剪贴板：\n{cmd}")
            }
            (Lang::Zh, false) => {
                format!("不在 iTerm 或 tmux 中，没法打开新标签。命令如下：\n{cmd}")
            }
            (Lang::En, true) => format!(
                "Not in iTerm or tmux, so no new tab. The command is on the clipboard:\n{cmd}"
            ),
            (Lang::En, false) => {
                format!("Not in iTerm or tmux, so no new tab. The command:\n{cmd}")
            }
        }
    }
    /// `app`: iTerm, Terminal or tmux.
    pub fn control_failed(self, app: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("操作 {app} 失败：{err}"),
            Lang::En => format!("Could not control {app}: {err}"),
        }
    }
    /// For `--open` from Claude Code, when the session belongs to the current
    /// directory but could not be switched to by typing: hand over the command.
    pub fn slash_resume(self, id: &str, copied: bool) -> String {
        match (self, copied) {
            (Lang::Zh, true) => format!(
                "会话属于当前目录，没能自动键入。在 Claude Code 中输入（已复制到剪贴板）：\n/resume {id}"
            ),
            (Lang::Zh, false) => {
                format!("会话属于当前目录，没能自动键入。在 Claude Code 中输入：\n/resume {id}")
            }
            (Lang::En, true) => format!(
                "The session belongs to this directory but could not be typed in for you. In Claude Code, enter (copied to the clipboard):\n/resume {id}"
            ),
            (Lang::En, false) => format!(
                "The session belongs to this directory but could not be typed in for you. In Claude Code, enter:\n/resume {id}"
            ),
        }
    }
    /// `--open` typed `/resume <id>` into the terminal Claude Code runs in.
    pub fn typed_resume(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("已在当前标签键入 /resume {id}，本轮回复结束后切换"),
            Lang::En => format!(
                "Typed /resume {id} into this tab; Claude Code switches when this reply ends"
            ),
        }
    }
    /// `--open` was given the session Claude Code is running right now.
    pub fn is_current_session(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("{id} 就是当前会话，无需切换"),
            Lang::En => format!("{id} is the current session; nothing to switch to"),
        }
    }
    pub fn open_not_found(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("没有找到会话：{id}"),
            Lang::En => format!("No session found: {id}"),
        }
    }
    pub fn open_ambiguous(self, id: &str, n: usize) -> String {
        match self {
            Lang::Zh => format!("{n} 个会话的 ID 以 {id} 开头，请多给几位"),
            Lang::En => format!("{n} sessions have IDs starting with {id}; give more of it"),
        }
    }
    pub fn rename_prompt(self) -> &'static str {
        self.pick("新名字> ", "New name> ")
    }
    pub fn rename_hint(self) -> &'static str {
        self.pick(
            "改名：回车保存  Esc 取消",
            "Rename: Enter saves  Esc cancels",
        )
    }
    pub fn rename_running(self) -> &'static str {
        self.pick(
            "会话正在运行，请在该会话里用 /rename 改名（Claude Code 会把内存里的旧标题再写回去，盖掉这里的改动）",
            "The session is running: use /rename inside it (Claude Code writes its own title again and would overwrite this one)",
        )
    }
    pub fn rename_empty(self) -> &'static str {
        self.pick("名称为空，未改名", "The name is empty; nothing renamed")
    }
    pub fn rename_bad_id(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("不是有效的会话 ID：{id}"),
            Lang::En => format!("Not a valid session ID: {id}"),
        }
    }
    pub fn renamed(self, id: &str, title: &str) -> String {
        match self {
            Lang::Zh => format!("已改名：{id} → {title}"),
            Lang::En => format!("Renamed {id} to: {title}"),
        }
    }
    pub fn help_rename(self) -> &'static str {
        self.pick(
            "给会话改名：--rename <ID> <新名称>（ID 可只给开头几位）；和 /rename 一样，\n\
             在对话记录末尾追加一行，已有内容不动。正在运行的会话不能改，请在其中用 /rename",
            "Rename a session: --rename <ID> <NAME> (an ID prefix is enough). Like /rename,\n\
             it appends one line to the transcript and leaves the rest alone. A running\n\
             session is refused: use /rename inside it",
        )
    }
    pub fn renewed_count(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("已续期 {n} 个会话"),
            Lang::En => format!("Renewed {n} {}", by_count(n, "session", "sessions")),
        }
    }
    pub fn renew_failed_count(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("{n} 个会话续期失败"),
            Lang::En => format!(
                "{n} {} could not be renewed",
                by_count(n, "session", "sessions")
            ),
        }
    }
    pub fn renew_needs_target(self) -> &'static str {
        self.pick(
            "--renew 要给会话 ID，或用 --due、--fav、--project、--since、--before、--branch、--running 之一圈定范围；不会一次续期全部会话",
            "--renew needs session IDs, or one of --due, --fav, --project, --since, --before, --branch, --running to pick the sessions; it never renews everything",
        )
    }
    pub fn renew_ids_and_filters(self) -> &'static str {
        self.pick(
            "--renew 给了会话 ID 就不能再加过滤参数",
            "--renew takes either session IDs or filters, not both",
        )
    }
    pub fn help_renew(self) -> &'static str {
        self.pick(
            "续期：把会话对话记录的修改时间改成现在，让 Claude Code 的清理重新计时，内容不变。\n\
             --renew <ID>...（ID 可只给开头几位），或配合 --due、--fav、--project 等过滤参数\n\
             续期符合条件的全部会话，如 --due --fav --renew；不给 ID 也不给过滤参数会被拒绝",
            "Renew: set the transcript's modified time to now so Claude Code's cleanup clock\n\
             starts over; the content is not changed. --renew <ID>... (a prefix is enough), or\n\
             with --due, --fav, --project etc. every session that matches, e.g. --due --fav\n\
             --renew; with neither IDs nor a filter it is refused",
        )
    }
    pub fn search_empty(self) -> &'static str {
        self.pick("搜索内容为空", "Nothing to search for")
    }
    pub fn search_summary(self, sessions: usize, messages: usize) -> String {
        match self {
            Lang::Zh => format!("{sessions} 个会话命中，共 {messages} 条消息"),
            Lang::En => format!(
                "{sessions} {} matched, {messages} {} in all",
                by_count(sessions, "session", "sessions"),
                by_count(messages, "message", "messages")
            ),
        }
    }
    /// One favorite in the session-start warning.
    pub fn expiring_item(self, title: &str, days: i64) -> String {
        match (self, days) {
            (Lang::Zh, d) if d <= 0 => format!("「{title}」随时可能被清理"),
            (Lang::Zh, d) => format!("「{title}」还剩约 {d} 天"),
            (Lang::En, d) if d <= 0 => format!("\"{title}\" may go any time"),
            (Lang::En, d) => format!(
                "\"{title}\" in about {d} {}",
                by_count(d as usize, "day", "days")
            ),
        }
    }
    pub fn favorites_expiring(self, items: &[String], period: u64) -> String {
        match self {
            Lang::Zh => format!(
                "cck：{} 个收藏的会话快被 Claude Code 自动清理了：{}。继续对话会重新计时，或运行 cck s --due --fav --renew 一次续期；想长期保留，把 ~/.claude/settings.json 的 cleanupPeriodDays（现为 {period}）调大",
                items.len(),
                items.join("、")
            ),
            Lang::En => format!(
                "cck: Claude Code's cleanup will soon delete {} favorite {}: {}. Continuing a session restarts its clock, or run cck s --due --fav --renew to renew them at once; to keep sessions longer, raise cleanupPeriodDays (now {period}) in ~/.claude/settings.json",
                items.len(),
                by_count(items.len(), "session", "sessions"),
                items.join(", ")
            ),
        }
    }
    pub fn orphan_commands(self, n: usize) -> String {
        match self {
            Lang::Zh => {
                format!("cck：{n} 个后台命令所属的会话已经退出，命令还在运行，用 cck t 查看")
            }
            Lang::En => format!(
                "cck: {n} background {} still running after {} session exited; see cck t",
                by_count(n, "command is", "commands are"),
                by_count(n, "its", "their")
            ),
        }
    }
    pub fn preview_modified(self) -> &'static str {
        self.pick("修改", "Modified")
    }
    pub fn preview_size(self) -> &'static str {
        self.pick("大小", "Size")
    }
    /// Size line of the preview: total, then transcript and other data.
    pub fn preview_size_split(self, total: &str, transcript: &str, extra: &str) -> String {
        match self {
            Lang::Zh => format!("{total}（记录 {transcript} + 附件 {extra}）"),
            Lang::En => format!("{total} (transcript {transcript} + data {extra})"),
        }
    }
    pub fn preview_project(self) -> &'static str {
        self.pick("项目", "Project")
    }
    pub fn cancelled(self) -> &'static str {
        self.pick("已取消", "Cancelled")
    }
    pub fn return_prompt(self) -> &'static str {
        self.pick(
            "（回车返回列表，q 退出）",
            "(Enter: back to list, q: quit) ",
        )
    }
    pub fn no_sessions_left(self) -> &'static str {
        self.pick("没有会话了", "No sessions left")
    }
    pub fn menu_select_hint(self) -> &'static str {
        self.pick(
            "输入要删除的编号（可多个：3 5 7，或范围：10-15）",
            "Enter numbers to delete (e.g. 3 5 7, or a range 10-15)",
        )
    }
    pub fn menu_keys(self) -> &'static str {
        self.pick(
            "  n 下一页  p 上一页  /关键词 搜索  / 清除搜索  q 退出",
            "  n next page  p previous page  /word search  / clear search  q quit",
        )
    }
    pub fn last_page(self) -> &'static str {
        self.pick("已经是最后一页", "Already on the last page")
    }
    pub fn first_page(self) -> &'static str {
        self.pick("已经是第一页", "Already on the first page")
    }
    pub fn no_matches(self) -> &'static str {
        self.pick("（没有匹配的会话）", "(no matching sessions)")
    }

    pub fn page(self, current: usize, total: usize) -> String {
        match self {
            Lang::Zh => format!("第 {current}/{total} 页。"),
            Lang::En => format!("Page {current}/{total}. "),
        }
    }
    pub fn filter_label(self, filter: &str, matched: usize) -> String {
        match self {
            Lang::Zh => format!("过滤「{filter}」: {matched} 个"),
            Lang::En => format!(
                "filter \"{filter}\": {matched} match{}",
                if matched == 1 { "" } else { "es" }
            ),
        }
    }
    pub fn skipped_running(self, id: &str, title: &str) -> String {
        match self {
            Lang::Zh => format!("跳过运行中的会话：{id}  {title}"),
            Lang::En => format!("Skipping running session: {id}  {title}"),
        }
    }
    pub fn will_delete(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("将删除 {n} 个会话："),
            Lang::En => format!("About to delete {n} session{}:", plural(n)),
        }
    }
    pub fn deleted_report(self, n: usize, freed: &str) -> String {
        match self {
            Lang::Zh => format!("已删除 {n} 个会话，释放 {freed}"),
            Lang::En => format!("Deleted {n} session{}, freed {freed}", plural(n)),
        }
    }
    pub fn orphans_report(self, n: usize, freed: &str) -> String {
        match self {
            Lang::Zh => format!("已清理 {n} 个残留，释放 {freed}"),
            Lang::En => format!("Cleaned {n} leftover{}, freed {freed}", plural(n)),
        }
    }
    /// The mark before a leftover's title.
    pub fn leftover_tag(self) -> &'static str {
        self.pick("残留", "leftover")
    }
    /// Hidden searchable words on leftover rows.
    pub fn leftover_word(self) -> &'static str {
        self.pick("残留 leftover", "leftover")
    }
    /// After a leftover's title, which is its first prompt.
    pub fn recalled_mark(self) -> &'static str {
        self.pick("（来自输入历史）", " (from prompt history)")
    }
    /// Title of a leftover without a first prompt in the history.
    pub fn no_transcript(self) -> &'static str {
        self.pick("（没有对话记录）", "(no transcript)")
    }
    /// Title of a leftover in a list that is not printed to a terminal.
    pub fn prompt_not_shown(self) -> &'static str {
        self.pick(
            "（输出不是终端，不显示第一句输入）",
            "(first prompt not shown: output is not a terminal)",
        )
    }
    pub fn unknown_project(self) -> &'static str {
        self.pick("项目未知", "unknown project")
    }
    /// In the header of the list by time.
    pub fn leftovers_hint(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("另有 {n} 个残留（Ctrl-S 查看）"),
            Lang::En => format!("{n} leftover{} (Ctrl-S to see)", plural(n)),
        }
    }
    /// In the header of the list by size, which shows them.
    pub fn leftovers_listed(self, n: usize, size: &str) -> String {
        match self {
            Lang::Zh => format!("含 {n} 个残留（{size}）"),
            Lang::En => format!("{n} leftover{} ({size})", plural(n)),
        }
    }
    /// In the header when leftovers could not be looked for.
    pub fn leftovers_not_listed(self) -> &'static str {
        self.pick(
            "残留未列出（有目录读不了）",
            "leftovers not listed (a directory cannot be read)",
        )
    }
    /// After `cck s -l` when leftovers could not be looked for.
    pub fn leftovers_unreadable(self, path: &str) -> String {
        match self {
            Lang::Zh => format!(
                "残留未列出：读不了 {path}（比如软链接指向没挂载的磁盘），无法确认哪些会话的对话记录已不在"
            ),
            Lang::En => format!(
                "Leftovers not listed: {path} cannot be read (a link into a disk not mounted, say), so which transcripts are gone is unknown"
            ),
        }
    }
    pub fn leftover_refused(self) -> &'static str {
        self.pick(
            "残留无法恢复、收藏或导出，只能用 Ctrl-X 删除",
            "Leftovers cannot be resumed, marked as favorites or exported, only deleted (Ctrl-X)",
        )
    }
    pub fn leftover_reason(self) -> &'static str {
        self.pick(
            "残留：这个会话的对话记录已经不在了（手动删除，或被 Claude Code 按 cleanupPeriodDays 自动清理），只剩下面这些数据",
            "Leftover: this session's transcript is gone (deleted by hand, or by Claude Code's cleanupPeriodDays cleanup); only the data below remains",
        )
    }
    pub fn leftover_parts(self) -> &'static str {
        self.pick("剩下的数据", "What remains")
    }
    pub fn part_label(self, kind: crate::claude::delete::PartKind) -> &'static str {
        use crate::claude::delete::PartKind;
        match kind {
            PartKind::Projects => self.pick(
                "工具输出和子代理记录",
                "tool outputs and sub-agent transcripts",
            ),
            PartKind::SessionEnv => self.pick("会话环境", "session environment"),
            PartKind::FileHistory => self.pick("文件快照", "file snapshots"),
            PartKind::Tasks => self.pick("任务数据", "task data"),
        }
    }
    pub fn first_prompt_label(self, history: &str) -> String {
        match self {
            Lang::Zh => format!("第一句输入（来自 {history}）"),
            Lang::En => format!("First prompt (from {history})"),
        }
    }
    pub fn leftover_delete_hint(self) -> &'static str {
        self.pick(
            "无法恢复，按 Ctrl-X 删除",
            "Cannot be resumed; Ctrl-X deletes it",
        )
    }
    /// Heading of the leftovers after the list of `cck s -l`.
    pub fn leftovers_section(self, n: usize, size: &str) -> String {
        match self {
            Lang::Zh => format!("残留（没有对话记录）· {n} 个 · {size}"),
            Lang::En => format!("Leftovers (no transcript) · {n} · {size}"),
        }
    }
    pub fn will_delete_leftovers(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("将删除 {n} 个残留（没有对话记录）："),
            Lang::En => format!("About to delete {n} leftover{} (no transcript):", plural(n)),
        }
    }
    pub fn leftover_skipped(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("跳过（已不再是残留）：{id}"),
            Lang::En => format!("Skipped (no longer a leftover): {id}"),
        }
    }
    /// What a delete confirmation is about: "3 sessions and 2 leftovers".
    pub fn delete_what(self, sessions: usize, leftovers: usize) -> String {
        match self {
            Lang::Zh => match (sessions, leftovers) {
                (n, 0) => format!("{n} 个会话"),
                (0, m) => format!("{m} 个残留"),
                (n, m) => format!("{n} 个会话和 {m} 个残留"),
            },
            Lang::En => {
                let s = format!("{sessions} session{}", plural(sessions));
                let o = format!("{leftovers} leftover{}", plural(leftovers));
                match (sessions, leftovers) {
                    (_, 0) => s,
                    (0, _) => o,
                    _ => format!("{s} and {o}"),
                }
            }
        }
    }
    /// The delete confirmation: `y` deletes.
    pub fn confirm_delete(self, what: &str, size: &str) -> String {
        match self {
            Lang::Zh => format!("删除 {what}（共 {size}）？无法恢复 [y/N] "),
            Lang::En => format!("Delete {what} ({size} in all)? This cannot be undone [y/N] "),
        }
    }
    /// The confirmation of many at once, or of favorites: only the count deletes.
    pub fn confirm_delete_typed(self, what: &str, size: &str, count: usize) -> String {
        match self {
            Lang::Zh => {
                format!("删除 {what}（共 {size}）？无法恢复。输入数量 {count} 确认，直接回车取消：")
            }
            Lang::En => format!(
                "Delete {what} ({size} in all)? This cannot be undone. Type {count} to confirm, or press Enter to cancel: "
            ),
        }
    }
    /// The last line of the delete list.
    pub fn history_kept(self, path: &str) -> String {
        match self {
            Lang::Zh => format!("输入历史（{path}）里的记录不会删除"),
            Lang::En => format!("What was typed stays in the prompt history ({path})"),
        }
    }
    pub fn will_unfavorite(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("将取消 {n} 个会话的收藏："),
            Lang::En => format!("About to unmark {n} favorite{}:", plural(n)),
        }
    }
    pub fn confirm_unfavorite(self) -> &'static str {
        self.pick("确认取消收藏？[y/N] ", "Unmark them? [y/N] ")
    }
    pub fn changed_since_listed(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("跳过（列出后对话记录有变化）：{id}"),
            Lang::En => format!("Skipped (its transcript changed since it was listed): {id}"),
        }
    }
    pub fn became_running(self, id: &str) -> String {
        match self {
            Lang::Zh => format!("跳过（刚刚变为运行中）：{id}"),
            Lang::En => format!("Skipped (started running just now): {id}"),
        }
    }
    pub fn delete_failed(self, id: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("删除失败：{id}：{err}"),
            Lang::En => format!("Failed to delete {id}: {err}"),
        }
    }
    pub fn bad_token(self, token: &str) -> String {
        match self {
            Lang::Zh => format!("无法识别：{token}"),
            Lang::En => format!("Not understood: {token}"),
        }
    }
    pub fn out_of_range(self, token: &str, max: usize) -> String {
        match self {
            Lang::Zh => format!("编号超出范围：{token}（有效 1-{max}）"),
            Lang::En => format!("Out of range: {token} (valid 1-{max})"),
        }
    }
}

/// Text of `cck tasks`.
impl Lang {
    pub fn tasks_scope(self) -> &'static str {
        self.pick("后台任务", "Background tasks")
    }
    pub fn tasks_counts(self, jobs: usize, shells: usize) -> String {
        match self {
            Lang::Zh => format!("{jobs} 个后台会话 · {shells} 条后台命令"),
            Lang::En => format!(
                "{jobs} background session{} · {shells} command{}",
                plural(jobs),
                plural(shells)
            ),
        }
    }
    pub fn tasks_keys(self) -> &'static str {
        self.pick(
            "Enter 进入  Ctrl-X 停止/移除  Ctrl-Y 复制命令  Ctrl-R 刷新\nTab 多选  Ctrl-L/Shift-↑↓ 区间  Esc 退出",
            "Enter open  Ctrl-X stop/remove  Ctrl-Y copy command  Ctrl-R refresh\nTab select  Ctrl-L/Shift-↑↓ range  Esc quit",
        )
    }
    pub fn group_jobs(self) -> &'static str {
        self.pick("后台会话", "Background sessions")
    }
    pub fn group_shells(self) -> &'static str {
        self.pick("后台命令", "Background commands")
    }
    pub fn item_count(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("{n} 个"),
            Lang::En => n.to_string(),
        }
    }
    pub fn no_tasks(self) -> &'static str {
        self.pick(
            "没有后台会话，也没有正在运行的后台命令。",
            "No background sessions and no running background commands.",
        )
    }
    pub fn job_blocked(self) -> &'static str {
        self.pick("阻塞", "blocked")
    }
    pub fn job_working(self) -> &'static str {
        self.pick("工作中", "working")
    }
    pub fn job_done(self) -> &'static str {
        self.pick("完成", "done")
    }
    pub fn shell_running(self) -> &'static str {
        self.pick("运行", "running")
    }
    pub fn shell_orphan(self) -> &'static str {
        self.pick("孤儿", "orphan")
    }
    pub fn session_exited(self) -> &'static str {
        self.pick("所属会话已退出", "its session exited")
    }
    pub fn label_state(self) -> &'static str {
        self.pick("状态", "State")
    }
    pub fn label_process(self) -> &'static str {
        self.pick("进程", "Process")
    }
    pub fn process_alive(self, pid: i64) -> String {
        match self {
            Lang::Zh => format!("运行中（pid {pid}）"),
            Lang::En => format!("running (pid {pid})"),
        }
    }
    pub fn process_exited(self) -> &'static str {
        self.pick("已退出", "exited")
    }
    pub fn label_updated(self) -> &'static str {
        self.pick("更新", "Updated")
    }
    pub fn label_created(self) -> &'static str {
        self.pick("创建", "Created")
    }
    pub fn label_dir(self) -> &'static str {
        self.pick("目录", "Directory")
    }
    pub fn label_needs(self) -> &'static str {
        self.pick("等你处理", "Waiting for")
    }
    pub fn label_reply(self) -> &'static str {
        self.pick("建议回复", "Suggested reply")
    }
    pub fn label_progress(self) -> &'static str {
        self.pick("进展", "Progress")
    }
    pub fn label_intent(self) -> &'static str {
        self.pick("最初的任务", "Started with")
    }
    pub fn label_timeline(self) -> &'static str {
        self.pick("最近动态", "Recent activity")
    }
    pub fn label_session(self) -> &'static str {
        self.pick("会话", "Session")
    }
    pub fn label_running_for(self) -> &'static str {
        self.pick("已运行", "Running for")
    }
    pub fn label_output(self) -> &'static str {
        self.pick("输出", "Output")
    }
    pub fn output_tail(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("最后 {n} 行输出"),
            Lang::En => format!("Last {n} lines of output"),
        }
    }
    pub fn no_output(self) -> &'static str {
        self.pick("（读不到输出文件）", "(output file not readable)")
    }
    pub fn will_act(self, n: usize) -> String {
        match self {
            Lang::Zh => format!("将执行 {n} 项操作："),
            Lang::En => format!("About to run {n} action{}:", plural(n)),
        }
    }
    pub fn act_stop(self) -> &'static str {
        self.pick("停止", "stop")
    }
    pub fn act_remove(self) -> &'static str {
        self.pick("移除", "remove")
    }
    pub fn act_end(self) -> &'static str {
        self.pick("结束", "end")
    }
    pub fn act_note_stop(self) -> &'static str {
        self.pick(
            "（对话保留，可再 attach）",
            "(conversation kept, attach again later)",
        )
    }
    pub fn act_note_remove(self) -> &'static str {
        self.pick(
            "（从列表移除，对话仍可 --resume）",
            "(off the list; still in --resume)",
        )
    }
    pub fn act_note_end(self) -> &'static str {
        self.pick("（连同它启动的子进程）", "(with the processes it started)")
    }
    pub fn confirm_act(self) -> &'static str {
        self.pick("确认？[y/N] ", "Proceed? [y/N] ")
    }
    pub fn running_cmd(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("运行：{cmd}"),
            Lang::En => format!("Running: {cmd}"),
        }
    }
    pub fn cmd_failed(self, cmd: &str, code: Option<i32>) -> String {
        let code = code.map_or_else(|| "?".to_string(), |c| c.to_string());
        match self {
            Lang::Zh => format!("命令失败（退出码 {code}）：{cmd}"),
            Lang::En => format!("Command failed (exit {code}): {cmd}"),
        }
    }
    pub fn shell_terminated(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("已结束：{cmd}"),
            Lang::En => format!("Ended: {cmd}"),
        }
    }
    pub fn shell_killed(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("没有响应 SIGTERM，已强制结束：{cmd}"),
            Lang::En => format!("Ignored SIGTERM, killed: {cmd}"),
        }
    }
    pub fn shell_gone(self, cmd: &str) -> String {
        match self {
            Lang::Zh => format!("已不在运行，未做任何操作：{cmd}"),
            Lang::En => format!("No longer running, nothing sent: {cmd}"),
        }
    }
    pub fn shell_stop_failed(self, cmd: &str, err: &str) -> String {
        match self {
            Lang::Zh => format!("结束失败：{cmd}：{err}"),
            Lang::En => format!("Failed to end {cmd}: {err}"),
        }
    }
    pub fn no_output_to_follow(self) -> &'static str {
        self.pick(
            "这条命令没有可查看的输出文件",
            "This command has no output file to follow",
        )
    }
    pub fn help_tasks(self) -> &'static str {
        self.pick(
            "查看和管理后台会话（claude --bg）和会话里的后台命令 [简写: t]",
            "View and manage background sessions (claude --bg) and shell commands sessions run [alias: t]",
        )
    }
}

/// Command-line help text (`cck --help`).
impl Lang {
    pub fn help_template(self) -> &'static str {
        self.pick(
            "{before-help}{about-with-newline}\n用法: {usage}\n\n{all-args}{after-help}",
            "{before-help}{about-with-newline}\n{usage-heading} {usage}\n\n{all-args}{after-help}",
        )
    }
    pub fn help_options(self) -> &'static str {
        self.pick("选项", "Options")
    }
    pub fn help_commands(self) -> &'static str {
        self.pick("命令", "Commands")
    }
    pub fn help_about(self) -> &'static str {
        self.pick(
            "Claude Code 工具集：管理本地会话和后台任务",
            "Claude Code toolkit: manage local sessions and background tasks",
        )
    }
    pub fn help_sessions(self) -> &'static str {
        self.pick(
            "浏览、搜索、恢复和删除本地会话（/resume 列出的那些）[简写: s]",
            "Browse, search, resume and delete local sessions (what /resume lists) [alias: s]",
        )
    }
    /// Examples and a pointer to the key help, after the commands in `cck --help`.
    pub fn help_root_after(self) -> &'static str {
        self.pick(
            "常用:
  cck s              当前目录所属项目的会话
  cck s -a           所有项目的会话（Ctrl-O 收藏，Ctrl-S 按大小排序）
  cck s --open <ID>  进入会话：运行中的切到它所在的标签或 tmux 窗格，否则在新标签恢复
  cck t              后台会话和后台命令

各界面的按键说明: cck s --help、cck t --help",
            "Examples:
  cck s              sessions of the project in the current directory
  cck s -a           sessions of every project (Ctrl-O favorite, Ctrl-S sort by size)
  cck s --open <ID>  go to a session: its tab or tmux pane if running, else a new tab
  cck t              background sessions and commands

Keys of each screen: cck s --help, cck t --help",
        )
    }
    /// Keys of the session finder, after the options in `cck sessions --help`.
    pub fn help_sessions_keys(self) -> &'static str {
        self.pick(
            "按键（模糊搜索界面）:
  Enter   恢复光标所在的会话（在会话原来的目录里）；会话正在运行时，切换到它
          所在的 tmux 窗格或 iTerm / Terminal 标签，后台会话则接入（claude attach）
          有选中的行时，Enter 改为删除选中的行，和 Ctrl-X 一样先列出清单再询问
  Ctrl-V  在新的 iTerm 标签中打开（在 tmux 里是新窗口），列表保留
          （Option 键设为 Esc+ 时也可用 Alt-Enter）
  Ctrl-F  分叉恢复：新的会话 ID，原会话不变
  Ctrl-Y  复制恢复命令
  Ctrl-T  切换搜标题 / 搜对话内容。搜内容时每个词都是精确匹配，不能用下面的标签
  Ctrl-S  切换按时间 / 按大小排序（大小 = 删除后能释放的空间），只在搜标题时可用
          按大小排序时也列出残留（对话记录已不存在、只剩其他数据的会话）
  Ctrl-O  收藏 / 取消收藏；收藏的会话排在最上面。Claude Code 仍会按
          cleanupPeriodDays（默认 30 天）自动清理不活跃的会话，收藏也不例外；
          离清理不到 7 天的会话，标题后标 ⌛ 和剩余天数
  Ctrl-R  给光标所在的会话改名：搜索框变成改名框，里面是当前标题，回车保存，Esc 或留空取消。
          和 /rename 一样在对话记录末尾追加一行；正在运行的会话不能改，
          请在其中用 /rename。命令行：cck s --rename <ID> <新名称>
  Alt-R   续期选中的会话（没选就是光标所在的）：把对话记录的修改时间改成现在，Claude Code
          的清理重新计时，⌛ 消失，内容不变，不用确认。需要 Option 键设为 Esc+。
          命令行：cck s --due --fav --renew
  Ctrl-E  把选中的会话（没选就是光标所在的）导出成 Markdown，放进当前目录的
          cck-export/：只有你和 Claude 写的文字，不含工具调用和输出
  Tab     多选
  Ctrl-L  区间选择：在起点按一次（行首出现 ◆），移到终点再按一次，
          选中两者之间的所有行；改搜索词后起点作废
  Shift-↑ / Shift-↓  从第一次按下的行起扩选到光标，反方向按会收回，
          越过起点就往另一边选；之前选中的行不受影响
          （预览栏滚动改用 Alt-↑ / Alt-↓）
  Ctrl-A  全选列表里显示的行；已经全选时取消全选，部分选中时反选。
          先过滤再全选：加 -a 时搜标题输入 'shop-api，会留下标题或项目
          路径里含 shop-api 的所有会话，shop-api-v2 这样的项目也在内
          （词前加 ' 表示精确匹配）。确认删除前，先看清 Ctrl-X 列出的清单
  Ctrl-X  删除选中的会话，先列出清单并询问 [y/N]；运行中的会话不会被删；
          残留（对话记录已不存在的会话）只在选中时删除，不会顺带清理
          一次删 10 项及以上，或其中有收藏时，要输入数量确认，只按 y 不会删除
  ? F1 Ctrl-H  帮助页：全部按键和搜索说明。搜索框为空时按 ? 打开，有字时 ?
          照常输入；F1、Ctrl-H 任何时候都可以。q 或 Esc 回到列表，搜索状态不变
  Esc     退出，Ctrl-D、Ctrl-G 也可以

搜标题时，每行还带有看不见的标签，可以和别的词一起输入；词前加 ' 表示精确匹配:
  is:fav  收藏的会话      is:run  运行中的会话      is:due  离清理不到 7 天的会话
  p:名称  项目目录名      b:分支  git 分支（记录里有时才有）
  例：'is:fav    !is:run    'is:due | 'is:fav    'p:shop    'b:main
  启动时也可用 --fav、--project、--since 等参数先过滤（见 cck s --help）",
            "Keys (fuzzy finder):
  Enter   resume the highlighted session (in its own directory); if it is running,
          switch to its tmux pane or iTerm / Terminal tab, or attach to it if it
          runs in the background. With rows selected, Enter deletes them instead,
          listing them and asking first, as Ctrl-X does
  Ctrl-V  open it in a new iTerm tab (a new window inside tmux) and keep the list
          (also Alt-Enter when the Option key sends Esc+)
  Ctrl-F  fork: resume under a new session ID, the original stays unchanged
  Ctrl-Y  copy the resume command
  Ctrl-T  switch between searching titles and message text; in message text every
          word is an exact match, and the tags below do not work
  Ctrl-S  switch between sorting by time and by size (size = what deleting frees),
          only when searching titles

          (the list by size also shows leftovers: sessions with no transcript left)
  Ctrl-O  mark / unmark as favorite; favorites are listed first. Claude Code still
          deletes idle sessions after cleanupPeriodDays (default 30), favorites too;
          sessions it may delete within 7 days show ⌛ and the days left
  Ctrl-R  rename the highlighted session: the search box becomes a name box
          holding its title; Enter saves, Esc or an empty name cancels. Like /rename it appends one line to the
          transcript; a running session is refused, use /rename inside it.
          From the shell: cck s --rename <ID> <NAME>
  Alt-R   renew the selected sessions (the highlighted one if none is): set the
          transcript's modified time to now so Claude Code's cleanup clock starts over,
          the ⌛ goes away, the content is not changed, no confirmation. Needs the Option
          key to send Esc+. From the shell: cck s --due --fav --renew
  Ctrl-E  export the selected sessions (the highlighted one if none is) to Markdown
          in cck-export/ under the current directory: the text you and Claude
          wrote, not tool calls or output
  Tab     select several
  Ctrl-L  select a range: press it on the first row (marked ◆), move to
          the last and press it again; typing forgets the first row
  Shift-↑ / Shift-↓  select from the row first pressed on to the cursor: going
          back takes rows off, going past that row selects on its other side;
          rows selected before stay (Alt-↑ / Alt-↓ scroll the preview)
  Ctrl-A  select every row shown; when all are selected, unselect them; a partial
          selection is inverted. Filter first: with -a, 'shop-api in the title
          list keeps each session whose title or project path contains shop-api,
          those of a project named shop-api-v2 too (a word starting with ' must
          match exactly). Before you confirm a delete, read the list Ctrl-X shows
  Ctrl-X  delete the selected sessions after listing them and asking [y/N];
          running sessions are never deleted; leftovers (sessions whose
          transcript is gone) are deleted only when selected
          deleting 10 or more at once, or any favorite, asks for the count, not y
  ? F1 Ctrl-H  the help page: every key and the search syntax. ? opens it when the
          search box is empty and is typed as usual otherwise; F1 and Ctrl-H work
          any time. q or Esc go back to the list, the search as it was
  Esc     quit; Ctrl-D and Ctrl-G quit too

When searching titles, every row also carries hidden tags you can type along with
other words; a word starting with ' must match exactly:
  is:fav  favorite sessions    is:run  running sessions
  is:due  sessions the cleanup may delete within 7 days
  p:name  project directory    b:name  git branch (when the transcript has one)
  e.g. 'is:fav    !is:run    'is:due | 'is:fav    'p:shop    'b:main
  Flags such as --fav, --project and --since filter before the finder opens
  (see cck s --help)",
        )
    }
    /// Keys of `cck tasks`, after the options in its `--help`.
    pub fn help_tasks_keys(self) -> &'static str {
        self.pick(
            "按键:
  Enter   后台会话：进入（claude attach）；后台命令：跟踪输出（tail -f）
  Ctrl-X  后台会话：运行中就停止（claude stop），已退出就移除（claude rm）；
          后台命令：结束它和子进程（SIGTERM，3 秒后 SIGKILL）。都会先询问 [y/N]
  Ctrl-Y  复制 Enter 会执行的命令
  Ctrl-R  刷新
  Tab     多选
  Ctrl-L  区间选择：在起点按一次，移到终点再按一次
  Shift-↑ / Shift-↓  从第一次按下的行起扩选，反方向按会收回
          （预览栏滚动改用 Alt-↑ / Alt-↓）
  Esc     退出",
            "Keys:
  Enter   background session: attach (claude attach); command: follow output (tail -f)
  Ctrl-X  background session: stop if running (claude stop), else remove (claude rm);
          command: end it and its children (SIGTERM, SIGKILL after 3 s). Asks [y/N] first
  Ctrl-Y  copy the command Enter would run
  Ctrl-R  refresh
  Tab     select several
  Ctrl-L  select a range: press it on the first row, then on the last
  Shift-↑ / Shift-↓  select from the row first pressed on; going back takes rows
          off (Alt-↑ / Alt-↓ scroll the preview)
  Esc     quit",
        )
    }
    pub fn help_completions(self) -> &'static str {
        self.pick("打印 shell 补全脚本", "Print a shell completion script")
    }
    pub fn help_shell(self) -> &'static str {
        self.pick(
            "为哪种 shell 生成：bash、zsh、fish、elvish 或 powershell",
            "The shell to generate it for: bash, zsh, fish, elvish or powershell",
        )
    }
    /// How to load the script, after the arguments in `cck completions --help`. Each
    /// line runs `cck` when the shell starts, so upgrades bring new commands along.
    pub fn help_completions_install(self) -> &'static str {
        self.pick(
            "启用补全（运行所用 shell 的那一行，新开的终端里生效）:
  zsh   echo 'eval \"$(cck completions zsh)\"' >> ~/.zshrc
  bash  echo 'eval \"$(cck completions bash)\"' >> ~/.bashrc
  fish  echo 'cck completions fish | source' > ~/.config/fish/completions/cck.fish

zsh 需要 .zshrc 里已调用 compinit（oh-my-zsh 等框架会调用）。
说明文字使用界面语言；要换语言就加 --lang，例如 cck --lang en completions zsh。",
            "Turn completion on (run the line for your shell; new terminals pick it up):
  zsh   echo 'eval \"$(cck completions zsh)\"' >> ~/.zshrc
  bash  echo 'eval \"$(cck completions bash)\"' >> ~/.bashrc
  fish  echo 'cck completions fish | source' > ~/.config/fish/completions/cck.fish

zsh needs compinit in .zshrc (frameworks such as oh-my-zsh run it).
Descriptions are in the UI language; for another one add --lang,
e.g. cck --lang zh completions zsh.",
        )
    }
    pub fn help_init(self) -> &'static str {
        self.pick(
            "打印 shell 集成：退出从列表恢复的会话后，shell 停在该会话的目录",
            "Print shell integration: after a session resumed from the list exits, stay in its directory",
        )
    }
    pub fn help_init_shell(self) -> &'static str {
        self.pick(
            "为哪种 shell 生成：zsh、bash 或 fish",
            "The shell to generate it for: zsh, bash or fish",
        )
    }
    /// How to load the function, after the arguments in `cck init --help`.
    pub fn help_init_install(self) -> &'static str {
        self.pick(
            "启用（运行所用 shell 的那一行，新开的终端里生效）:
  zsh   echo 'eval \"$(cck init zsh)\"' >> ~/.zshrc
  bash  echo 'eval \"$(cck init bash)\"' >> ~/.bashrc
  fish  echo 'cck init fish | source' >> ~/.config/fish/config.fish

它定义一个名为 cck 的 shell 函数：在 cck s 的列表里按 Enter（或 Ctrl-F）恢复会话，
退出 Claude 后，shell 就停在该会话的目录。切到运行中的会话、在新标签打开时不变。
不加这一行，cck 的行为和以前一样。",
            "Turn it on (run the line for your shell; new terminals pick it up):
  zsh   echo 'eval \"$(cck init zsh)\"' >> ~/.zshrc
  bash  echo 'eval \"$(cck init bash)\"' >> ~/.bashrc
  fish  echo 'cck init fish | source' >> ~/.config/fish/config.fish

It defines a shell function named cck: when you resume a session from the cck s
list (Enter or Ctrl-F) and Claude exits, the shell stays in that session's
directory. Switching to a running session or opening a new tab changes nothing.
Without this line cck works as before.",
        )
    }
    pub fn help_arguments(self) -> &'static str {
        self.pick("参数", "Arguments")
    }
    pub fn help_all_projects(self) -> &'static str {
        self.pick(
            "列出所有项目的会话，按项目分组",
            "List sessions of every project, grouped by project",
        )
    }
    pub fn help_menu(self) -> &'static str {
        self.pick(
            "用编号菜单代替模糊搜索界面",
            "Use the numbered menu instead of the fuzzy finder",
        )
    }
    pub fn help_list(self) -> &'static str {
        self.pick(
            "只打印列表就退出（输出不是终端时默认如此）",
            "Print the list and exit (also the default when output is not a terminal)",
        )
    }
    pub fn help_open(self) -> &'static str {
        self.pick(
            "进入会话（可只给 ID 开头几位），供 Claude Code 等无法用界面的场合：\n\
             正在运行的切到它所在的 tmux 窗格或 iTerm / Terminal 标签；\n\
             否则在新标签（tmux 里是新窗口）恢复；\n\
             在 Claude Code 里且会话属于当前目录时，在 tmux 或 iTerm 中直接向当前标签\n\
             键入 /resume（输入框为空时；本轮结束后切换），否则给出 /resume 命令",
            "Go to a session (an ID prefix is enough), for places like Claude Code where\n\
             the finder cannot run: switch to its tmux pane or iTerm / Terminal tab if it\n\
             is running, otherwise resume it in a new tab (a new window inside tmux); from\n\
             Claude Code, for a session of the current directory, in tmux or iTerm type\n\
             /resume into the current tab (if its input box is empty; it switches when\n\
             the reply ends), otherwise print the /resume command",
        )
    }
    pub fn help_new_tab(self) -> &'static str {
        self.pick(
            "配合 --open：即使会话属于当前目录，也在新标签中打开，不在原地切换",
            "With --open: open the session in a new tab even if it belongs to the current\n\
             directory, instead of switching in place",
        )
    }
    pub fn help_search(self) -> &'static str {
        self.pick(
            "按对话内容搜索并打印结果：一条消息（或标题）包含所有词即命中，不分大小写；\n\
             配合 -a 搜所有项目",
            "Search message text and print the matches: a message (or title) matches when\n\
             it contains every word, ignoring case; add -a to search every project",
        )
    }
    pub fn help_export(self) -> &'static str {
        self.pick(
            "把会话导出成 Markdown（可只给 ID 开头几位，可给多个）：只有你和 Claude 写的文字，\n\
             不含工具调用和输出；默认放进当前目录的 cck-export/",
            "Export sessions to Markdown (ID prefixes are enough; several at once): the text\n\
             you and Claude wrote, not tool calls or output; into cck-export/ under the\n\
             current directory unless --to is given",
        )
    }
    pub fn help_to(self) -> &'static str {
        self.pick(
            "导出到这个目录（没有就创建）",
            "Export into this directory (made if missing)",
        )
    }
    pub fn help_project(self) -> &'static str {
        self.pick(
            "只要项目路径含这段文字的会话（不分大小写；隐含 -a）",
            "Only sessions whose project path contains this text (ignoring case; implies -a)",
        )
    }
    pub fn help_since(self) -> &'static str {
        self.pick(
            "只要这个时间之后修改过的会话：<N>h、<N>d、<N>w 或日期 YYYY-MM-DD",
            "Only sessions modified since then: <N>h, <N>d, <N>w or a date YYYY-MM-DD",
        )
    }
    pub fn help_before(self) -> &'static str {
        self.pick(
            "只要这个时间之前修改的会话：<N>h、<N>d、<N>w 或日期 YYYY-MM-DD",
            "Only sessions last modified before then: <N>h, <N>d, <N>w or a date YYYY-MM-DD",
        )
    }
    pub fn help_fav(self) -> &'static str {
        self.pick("只要收藏的会话", "Only favorite sessions")
    }
    pub fn help_running(self) -> &'static str {
        self.pick("只要运行中的会话", "Only running sessions")
    }
    pub fn help_due(self) -> &'static str {
        self.pick(
            "只要 Claude Code 可能在 7 天内清理的会话（带 ⌛ 的）",
            "Only sessions Claude Code's cleanup may delete within 7 days (marked ⌛)",
        )
    }
    pub fn help_branch(self) -> &'static str {
        self.pick(
            "只要 git 分支名含这段文字的会话（不分大小写）",
            "Only sessions whose git branch contains this text (ignoring case)",
        )
    }
    pub fn help_json(self) -> &'static str {
        self.pick(
            "以 JSON 输出列表或搜索结果（供脚本和 Claude Code 使用）",
            "Print the list or the search results as JSON (for scripts and Claude Code)",
        )
    }
    pub fn help_lang(self) -> &'static str {
        self.pick(
            "界面语言：zh 或 en（默认跟随系统）",
            "UI language: zh or en (default: follow the system)",
        )
    }
    pub fn help_version(self) -> &'static str {
        self.pick("打印版本号", "Print version")
    }
    pub fn help_help(self) -> &'static str {
        self.pick("打印帮助", "Print help")
    }
}

/// `one` or `many`, by `n`.
fn by_count(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// See [`Lang::help_page`].
const HELP_PAGE_ZH: &str = "\
## 打开
  Enter   恢复光标所在的会话（在会话原来的目录里）。会话正在运行时，切换到它所在的 tmux 窗格或 iTerm / Terminal 标签；后台会话则接入（claude attach）
  Ctrl-V  在新的 iTerm 标签中打开（在 tmux 里是新窗口），列表保留。Option 键设为 Esc+ 时也可用 Alt-Enter
  Ctrl-F  分叉恢复：新的会话 ID，原会话不变
  Ctrl-Y  复制恢复命令

## 搜索与过滤
  搜标题（默认）是模糊匹配，空格分隔多个词，都要匹配；词的前后可以加符号：
    'word   精确匹配（含这段文字）
    ^word   以它开头
    word$   以它结尾
    !word   不含它
    a | b   满足其中之一
  Ctrl-T  切换搜标题 / 搜对话内容。搜内容时每个词都是精确匹配，不能用下面的标签
  搜标题时，每行还带有看不见的标签，可以和别的词一起输入；词前加 ' 表示精确匹配：
    is:fav  收藏的会话
    is:run  运行中的会话
    is:due  离清理不到 7 天的会话
    p:名称  项目目录名
    b:分支  git 分支（记录里有时才有）
    例：'is:fav    !is:run    'is:due | 'is:fav    'p:shop    'b:main
  启动时也可以用 --fav、--project、--since 等参数先过滤（见 cck s --help）

## 排序
  Ctrl-S  切换按时间 / 按大小排序（大小 = 删除后能释放的空间）。只在搜标题时可用
          按大小排序时也列出残留（对话记录已不存在、只剩其他数据的会话）

## 收藏与清理提醒
  Ctrl-O  收藏 / 取消收藏；收藏的会话排在最上面
  Claude Code 仍会按 cleanupPeriodDays（默认 30 天）自动清理不活跃的会话，收藏也不例外。离清理不到 7 天的会话，标题后标 ⌛ 和剩余天数

## 改名
  Ctrl-R  给光标所在的会话改名：搜索框变成改名框，里面是当前标题，回车保存，Esc 或留空取消；列表不动，回到原来的搜索词和光标位置
  和 /rename 一样，在对话记录末尾追加一行，已有内容不动。正在运行的会话不能改，请在其中用 /rename。命令行：cck s --rename <ID> <新名称>

## 续期
  Alt-R   续期选中的会话（没选就是光标所在的）：把对话记录的修改时间改成现在，Claude Code 的清理重新计时，⌛ 消失，会话移到列表最上面；内容不变，不用确认，正在运行的会话也可以。需要终端的 Option 键设为 Esc+（iTerm 默认不是）
  命令行：cck s --renew <ID>...，或 cck s --due --fav --renew 续期符合过滤条件的全部会话

## 选择
  Tab     多选
  Ctrl-L  区间选择：在起点按一次（行首出现 ◆），移到终点再按一次，选中两者之间的所有行；改搜索词后起点作废
  Shift-↑ / Shift-↓  从第一次按下的行起扩选到光标，反方向按会收回，越过起点就往另一边选；之前选中的行不受影响
  Ctrl-A  全选列表里显示的行；已经全选时取消全选，部分选中时反选。先过滤再全选：加 -a 时搜标题输入 'shop-api，会留下标题或项目路径里含 shop-api 的所有会话

## 删除
  Ctrl-X  删除选中的会话（没选就是光标所在的）。有选中的行时，按 Enter 也是删除
  删除前先列出清单并询问 [y/N]，确认之前先看清清单。运行中的会话不会被删；残留只在选中时删除，不会顺带清理。一次删 10 项及以上，或其中有收藏时，要输入数量确认，只按 y 不会删除

## 导出
  Ctrl-E  把选中的会话（没选就是光标所在的）导出成 Markdown，放进当前目录的 cck-export/：只有你和 Claude 写的文字，不含工具调用和输出

## 预览栏
  Alt-↑ / Alt-↓  滚动右侧的预览栏

## 帮助
  ? / F1 / Ctrl-H  打开本页。搜索框为空时按 ? 打开，有字时 ? 照常输入；F1 和 Ctrl-H 任何时候都可以
  q / Esc  回到列表，搜索词、光标所在的会话和搜标题 / 搜内容模式都保持不变（选中的行不保留）

## 退出
  Esc / Ctrl-D / Ctrl-G  退出
";

/// See [`Lang::help_page`].
const HELP_PAGE_EN: &str = "\
## Open
  Enter   resume the highlighted session (in its own directory). If it is running, switch to its tmux pane or iTerm / Terminal tab; a background session is attached to (claude attach)
  Ctrl-V  open it in a new iTerm tab (a new window inside tmux) and keep the list; also Alt-Enter when the Option key sends Esc+
  Ctrl-F  fork: resume under a new session ID, the original stays unchanged
  Ctrl-Y  copy the resume command

## Search and filter
  Searching titles (the default) is fuzzy: words are separated by spaces and all must match; a word can carry a sign:
    'word   exact match (contains this text)
    ^word   starts with it
    word$   ends with it
    !word   does not contain it
    a | b   either one
  Ctrl-T  switch between searching titles and message text. In message text every word is an exact match, and the tags below do not work
  When searching titles, every row also carries hidden tags you can type along with other words; a word starting with ' must match exactly:
    is:fav  favorite sessions
    is:run  running sessions
    is:due  sessions the cleanup may delete within 7 days
    p:name  project directory
    b:name  git branch (when the transcript has one)
    e.g. 'is:fav    !is:run    'is:due | 'is:fav    'p:shop    'b:main
  Flags such as --fav, --project and --since filter before the finder opens (see cck s --help)

## Sort
  Ctrl-S  switch between sorting by time and by size (size = what deleting frees). Only when searching titles
          the list by size also shows leftovers: sessions with no transcript left

## Favorites and cleanup
  Ctrl-O  mark / unmark as favorite; favorites are listed first
  Claude Code still deletes idle sessions after cleanupPeriodDays (default 30), favorites too. Sessions it may delete within 7 days show ⌛ and the days left

## Rename
  Ctrl-R  rename the highlighted session: the search box becomes a name box holding its title, Enter saves, Esc or an empty name cancels; the list stays put and the same query and cursor come back
  Like /rename, it appends one line to the transcript and leaves the rest alone. A running session is refused: use /rename inside it. From the shell: cck s --rename <ID> <NAME>

## Renew
  Alt-R   renew the selected sessions (the highlighted one if none is): set the transcript's modified time to now so Claude Code's cleanup clock starts over; the ⌛ goes away and the session moves to the top. The content is not changed, there is no confirmation, and a running session is fine. Needs the terminal's Option key to send Esc+ (iTerm's default does not)
  From the shell: cck s --renew <ID>..., or cck s --due --fav --renew to renew every session the filters match

## Select
  Tab     select several
  Ctrl-L  select a range: press it on the first row (marked ◆), move to the last and press it again; typing forgets the first row
  Shift-↑ / Shift-↓  select from the row first pressed on to the cursor: going back takes rows off, going past that row selects on its other side; rows selected before stay
  Ctrl-A  select every row shown; when all are selected, unselect them; a partial selection is inverted. Filter first: with -a, 'shop-api in the title list keeps each session whose title or project path contains shop-api

## Delete
  Ctrl-X  delete the selected sessions (the highlighted one if none is). With rows selected, Enter deletes them too
  The sessions are listed and you are asked [y/N] first: read the list before you confirm. Running sessions are never deleted; leftovers are deleted only when selected. Deleting 10 or more at once, or any favorite, asks you to type the count, not y

## Export
  Ctrl-E  export the selected sessions (the highlighted one if none is) to Markdown in cck-export/ under the current directory: the text you and Claude wrote, not tool calls or output

## Preview pane
  Alt-↑ / Alt-↓  scroll the preview pane on the right

## Help
  ? / F1 / Ctrl-H  open this page. ? opens it when the search box is empty and is typed as usual otherwise; F1 and Ctrl-H work any time
  q / Esc  back to the list; the search, the highlighted session and the title / message mode stay as they were (selected rows do not)

## Quit
  Esc / Ctrl-D / Ctrl-G  quit
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locale_values() {
        assert_eq!(parse_locale("zh_CN.UTF-8"), Some(Lang::Zh));
        assert_eq!(parse_locale("zh-Hans"), Some(Lang::Zh));
        assert_eq!(parse_locale("ZH_TW"), Some(Lang::Zh));
        assert_eq!(parse_locale("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(parse_locale("ja_JP.UTF-8"), Some(Lang::En));
        assert_eq!(parse_locale(""), None);
        assert_eq!(parse_locale("C"), None);
        assert_eq!(parse_locale("C.UTF-8"), None);
        assert_eq!(parse_locale("POSIX"), None);
    }

    #[test]
    fn flag_values() {
        assert_eq!(Lang::from_flag("zh"), Some(Lang::Zh));
        assert_eq!(Lang::from_flag("en"), Some(Lang::En));
        assert_eq!(Lang::from_flag("zh_CN"), None);
        assert_eq!(Lang::from_flag(""), None);
    }

    #[test]
    fn english_plurals() {
        assert_eq!(Lang::En.group_header("x", 1), "── x · 1 session ──");
        assert_eq!(Lang::En.group_header("x", 2), "── x · 2 sessions ──");
    }
}
