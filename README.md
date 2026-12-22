# cc-toolkit

English | [简体中文](README.zh-CN.md)

`cck` is a small toolkit for Claude Code users:

- `cck sessions` lets you browse, search, resume and delete the local conversations that `/resume` lists, across all projects and down to the text of every message. In Claude Code itself, `/resume` cannot delete them and `claude purge` works on a whole project.
- `cck tasks` shows what Claude Code is running in the background, the background sessions (`claude --bg`) and the shell commands sessions started (dev servers, watchers), and lets you open, stop or remove them.

![cck sessions: browse sessions grouped by project, filter by title, search message text, sort by size](docs/images/demo-en.gif)

> Unofficial community tool, not affiliated with Anthropic. It reads Claude Code's local data files, whose format is internal and may change between versions.

## Features

- **Fuzzy finder** — type to search titles, IDs and project names; a preview pane shows the first messages of the highlighted session. Enter resumes the session in its own directory, or switches to its tmux pane or iTerm / Terminal tab if it is running; Ctrl-V opens it in a new iTerm tab (a new window inside tmux); Ctrl-X deletes (Tab to select several); Ctrl-S sorts by size to find what takes the most space; Ctrl-O marks favorites, which are listed first; Ctrl-R renames the highlighted session; Ctrl-E exports sessions to Markdown.
- **Full-text search** — Ctrl-T switches to searching what you and Claude wrote in every session, with the matching part of each message shown.
- **Numbered menu** (`--menu`) — pick by number or range (`3 5 10-12`), `/word` to filter. Works in any terminal.
- **All projects at once** (`--all-projects`) — grouped by project, most recently active first, labelled with each project's real directory.
- **Cleanup countdown** — Claude Code deletes sessions idle for `cleanupPeriodDays` (default 30). The preview shows when each session may go, and the list marks those with 7 days or less left (`⌛3d`), so you can continue or export them in time.
- **Safe by default** — running sessions are marked and never deleted; every delete lists what will go and asks `[y/N]` (default No); nothing is deleted when output is piped.
- **Background tasks** (`cck tasks`) — background sessions with their state (blocked ones first, with what they are waiting for) and shell commands with their owning session and live output, including orphans left running after their session exited.
- **Claude Code plugin** — ask Claude for "the session where we discussed X" and it searches by content and opens it for you; new sessions warn about favorites that cleanup will delete soon. See "From Claude Code".
- **Chinese / English UI** (including `--help`), following the system locale; switch with `--lang`.
- A single self-contained binary for macOS and Linux, no runtime dependencies. Loads 150 sessions (1.6 GB of transcripts) in under a second.

## Install

**Homebrew** (macOS / Linux):

```sh
brew install yyrise/tap/cck
```

**Cargo** (Rust 1.91+):

```sh
cargo install --locked cck
```

**cargo-binstall** (downloads the prebuilt binary below instead of compiling):

```sh
cargo binstall cck
```

**Prebuilt binary** (macOS / Linux, x86_64 / arm64): download the archive for your platform from [Releases](https://github.com/YYRise/cc-toolkit/releases), then put `cck` on your `PATH`:

```sh
tar -xzf cck-*.tar.gz
mv cck-*/cck ~/.local/bin/  # or /usr/local/bin
```

**Shell completion** (optional): run the line for your shell, then open a new terminal. zsh needs `compinit` in `.zshrc` (frameworks such as oh-my-zsh run it). `cck completions elvish` and `cck completions powershell` print scripts for those shells too; load one the way your shell loads completion scripts.

```sh
echo 'eval "$(cck completions zsh)"' >> ~/.zshrc     # zsh
echo 'eval "$(cck completions bash)"' >> ~/.bashrc   # bash
echo 'cck completions fish | source' > ~/.config/fish/completions/cck.fish  # fish
```

**Shell integration** (optional): a program cannot change its shell's directory, so after you resume a session from the `cck s` list and quit Claude, the shell is back where you ran `cck`. With this line, it stays in the session's directory instead. Run the line for your shell, then open a new terminal.

```sh
echo 'eval "$(cck init zsh)"' >> ~/.zshrc                    # zsh
echo 'eval "$(cck init bash)"' >> ~/.bashrc                  # bash
echo 'cck init fish | source' >> ~/.config/fish/config.fish  # fish (3.1 or later)
```

It defines a shell function named `cck` that runs the real one with a temporary file (`CCK_CD_FILE`, made by `mktemp`). cck writes the session's directory there just before starting `claude`, only when it resumes (Enter) or forks (Ctrl-F) a session in this terminal; the function then `cd`s there once Claude exits. Switching to a running session, opening a new tab, attaching and copying the command leave the directory alone. Without the line, cck works as before.

## Usage

```sh
cck sessions            # sessions of the project in the current directory (alias: cck s)
cck s -a                # every project, grouped by project
cck s -m                # numbered menu instead of the fuzzy finder
cck s -l                # print the list and exit (default when output is not a terminal)
cck s --open <ID>       # go to a session without the finder (see "From Claude Code" below)
cck s --rename <ID> <NAME>  # rename a session, as /rename does (see "Rename" below)
cck s --renew <ID>...   # restart the cleanup clock of sessions (see "Renew" below)
cck s --due --fav --renew  # ... of every favorite about to be cleaned up
cck s --search "kms key" -a  # search message text and print the matches
cck s -l --json         # JSON output (also with --search)
cck s --since 3d --fav  # only sessions matching every filter (see "Filters" below)
cck s --export <ID>...  # export sessions to Markdown in ./cck-export (--to DIR for elsewhere)
cck --lang en s         # English UI for this run (zh or en)
cck -v                  # version
```

The bar at the top of the finder shows the keys in common use on one line: `Enter resume  Ctrl-V tab  Ctrl-T text  Ctrl-O fav  Ctrl-R rename  Tab select  Ctrl-X delete  ?/F1 help  Esc quit` (in message-text mode, Ctrl-T reads `titles`). The rest, with the search syntax, is on the help page: press `?` when the search box is empty (with text in it, `?` is a character of the query), or F1 or Ctrl-H at any time. The page fills the screen and scrolls with ↑ ↓, j/k, PgUp/PgDn, Space, g/G and Home/End; q or Esc returns to the list, with the search, the highlighted session and the title / message-text mode as they were (selected rows are not kept). Ctrl-H no longer deletes a character: Backspace does, as before (a terminal that sends Ctrl-H for Backspace would open the help page).

Fuzzy finder keys:

| Key | Action |
|---|---|
| typing | filter (fuzzy; start a word with `'` to match it exactly, e.g. `'redis`) |
| ↑ ↓ | move |
| Enter | resume the highlighted session: runs `claude --resume <id>` in the session's directory; if it is running, switch to its tmux pane or iTerm / Terminal tab. **With rows selected, Enter deletes them instead**, listing them and asking first, as Ctrl-X does |
| Ctrl-V | open the highlighted session in a new iTerm tab (a new window inside tmux) and keep the list, to open more (also Alt-Enter when iTerm's Option key sends Esc+) |
| Ctrl-F | resume as a fork (`--fork-session`): a new session id, the original stays as it was |
| Ctrl-Y | copy the resume command (`cd <dir> && claude --resume <id>`) to the clipboard |
| Ctrl-T | switch between searching titles and searching message text; in message text every word is an exact match, and the hidden tags (`is:fav`, `p:`, ...) do not work |
| Ctrl-S | switch between sorting by time and by size (only when searching titles); by size, sessions of all projects form one list, largest first, with leftovers (sessions with no transcript left; see *What gets deleted* below) among them |
| Ctrl-O | mark / unmark the selected sessions as favorites (the highlighted one if none is selected) |
| Ctrl-R | rename the highlighted session: the search line turns into a name line holding its title, Enter saves, Esc or an empty name cancels; see *Rename* below |
| Alt-R | renew the selected sessions (the highlighted one if none is selected): restart Claude Code's cleanup clock without changing their content; see *Renew* below. Needs the terminal's Option key to send Esc+ (not iTerm's default), as Alt-Enter does |
| Ctrl-E | export the selected sessions (the highlighted one if none is selected) to Markdown in `cck-export/` under the current directory; see *Export* below |
| Tab | select / unselect (multi-select) |
| Ctrl-L | select a range: press it on the first row (it gets a ◆), move to the last and press it again; every row in between is selected. Rows already selected stay selected and project headers are skipped. Typing a search forgets the first row |
| Shift-↑ Shift-↓ | select from the row you first press it on to the cursor, as file managers do: going back takes rows off again, going past that row selects on its other side. Rows selected before (Tab, Ctrl-L, Ctrl-A) stay selected |
| Alt-↑ Alt-↓ | scroll the preview (skim's Shift-↑ / Shift-↓) |
| Ctrl-A | select every row shown; when all are selected, unselect them; a partial selection is inverted. Filter first to narrow it down: listing every project (`-a`), `'shop-api` in the title list keeps each session whose title or project path contains shop-api, those of a project named shop-api-v2 too; without the `'`, fuzzy matching also catches loosely related titles. Before you confirm a delete, read the list Ctrl-X shows |
| Ctrl-X | delete the selected sessions and leftovers, or the highlighted one if none is selected (asks first; 10 or more at once, or any favorite among them, asks you to type the count) |
| ? F1 Ctrl-H | the help page (`?` only when the search box is empty) |
| Esc | quit (Ctrl-D and Ctrl-G quit too) |

Resuming replaces `cck` with `claude`, so when Claude Code exits you are back in your shell. If the session's directory no longer exists, it is resumed from the current directory. A running session is not resumed a second time (two processes would write one transcript):

- running in tmux: go to its pane. Inside the same tmux server, the client cck runs in switches there; otherwise the client showing that tmux session does, and its iTerm or Terminal tab comes to the front. If no client shows the session, cck attaches to it here (`tmux attach-session`); from inside another tmux server, where that would nest tmux, it prints the command to run outside tmux instead;
- open in iTerm or Terminal: switch to its tab (matched by the process's terminal device);
- a background session (`claude --bg`): attach to it (`claude attach`);
- its tab cannot be found (another terminal app, a tmux server whose socket is not in the usual place, ...): say so and ask whether to resume it here anyway, no by default. Use Ctrl-F to keep the two apart.

Full-text search covers the messages you typed and Claude's replies, not tool output. Matching is by exact substring (case-insensitive unless the query has capitals); several words must all appear.

### From Claude Code

With `cck` installed, install the plugin and just ask Claude for "the session where we discussed X" or to "open that session":

```
/plugin install cck --marketplace YYRise/cc-toolkit
```

Before Claude Code 2.1.275 it takes two steps: `/plugin marketplace add YYRise/cc-toolkit`, then `/plugin install cck@cc-toolkit`.

The plugin has two parts:

- **A skill**: Claude finds sessions by content with `cck s --search "<words>" -a --json` and by title or time with `cck s -l -a --json`; when several fit it asks you to pick one in a choice dialog (a table first if there are more than 4), then goes in with `cck s --open <ID>`. It never deletes sessions or edits files under `~/.claude` on its own; `--rename` writes to a transcript, so Claude Code asks before running it, and the skill only does so when you ask for a rename.
- **A session-start reminder**: checked once per new session. If Claude Code's `cleanupPeriodDays` cleanup will delete a favorite within 7 days, or background commands are still running after their session exited, one line says so; otherwise nothing is shown.

`cck s --open <ID>` (an ID prefix is enough) goes in according to the session's state:

| Session | What `--open` does |
|---|---|
| running | switch to its tmux pane or iTerm / Terminal tab (a tmux session no terminal shows is attached in a new tab); if none has it, fail instead of opening a second copy |
| running in the background | `claude attach` in a new iTerm tab or tmux window |
| not running, of the current directory | from Claude Code in tmux or iTerm: type `/resume <id>` into the current tab if its input box is empty, and Claude Code switches in place when the reply ends (`--new-tab` opens a new tab instead); otherwise print and copy `/resume <id>` to enter yourself |
| not running, of another directory | `cd <dir> && claude --resume <id>` in a new iTerm tab or tmux window |

Claude Code's `/resume` only switches to sessions of its own directory; others can only be opened in a new terminal, hence the last two rows. The typing goes only to the pane or tab of the `claude` process that runs the command, found by its terminal device, and only the text `/resume` plus the full session ID read from disk; with text in the input box, or if anything is unclear, nothing is typed. In iTerm a grey suggestion in the box also counts as text. The session that is already current is reported as such. Needs the release after 0.2.0. A new tab opens next to cck: inside tmux a new window of its tmux session, in iTerm a new tab. Elsewhere (Terminal cannot open tabs from a script) the command is copied to the clipboard and printed. If macOS asks whether to allow controlling iTerm or Terminal, allow it.

The skill declares `allowed-tools` for three read-only forms, `cck s --json --search`, `cck s --json -l` and `cck s --open`, so these run without asking while the skill is in use; `settings.json` needs no change. Export (`--export`) is not among them: it writes whole conversations to disk, so Claude Code asks first. Deleting takes Ctrl-X (or Enter with rows selected) and a confirmation in the finder. In non-interactive `claude -p` runs, also allow the skill itself (`--allowedTools "Skill(cck:cck)"`).

![Full-text search: each match shows the session, the speaker and the matching text](docs/images/content-en.png)

*Size* is what deleting the session frees: the transcript plus its tool outputs, sub-agent transcripts and file snapshots, listed separately in the preview. The header shows the total of every session in the list.

**Favorites** form their own block at the top of the list by time, with ★ before the title; type `'is:fav` to see only them (see "Filters"). The list is kept in `~/.local/share/cck/favorites.json` (under `XDG_DATA_HOME` if set); cck does not touch `~/.claude` for it. A favorite is only a mark: Claude Code still deletes idle sessions after `cleanupPeriodDays` (default 30 days), favorites too, and the preview shows roughly how many days are left. To keep sessions longer, raise `cleanupPeriodDays` in `~/.claude/settings.json`, e.g. to `3650`.

### Filters

Flags of `cck s` narrow the sessions before the finder opens, and apply to `-m`, `-l`, `--json` and `--search` too (a search then reads only the sessions that pass). All flags given must match. The finder header shows them; Ctrl-T full-text search uses the same set. They cannot be combined with `--open`, `--rename` or `--export`; with `--renew` they pick the sessions to renew.

| Flag | Keeps |
|---|---|
| `--project <TEXT>` | sessions whose project path contains TEXT, ignoring case; implies `-a` |
| `--since <WHEN>` / `--before <WHEN>` | last modified at or after / before WHEN: `<N>h`, `<N>d`, `<N>w` ago, or a date `YYYY-MM-DD` (local midnight) |
| `--fav` / `--running` | favorites / running sessions |
| `--due` | sessions Claude Code's cleanup may delete within 7 days (the ⌛ ones) |
| `--branch <TEXT>` | sessions whose git branch (the last one in the transcript) contains TEXT, ignoring case |

```sh
cck s -l --since 3d                 # what I touched in the last three days
cck s --json --fav --due            # favorites about to be cleaned up
cck s --search "kms" --project shop # search one project only
```

Inside the finder (searching titles), every row also carries hidden tags. Type them with other words; start one with `'` to match it exactly, `!` to exclude it, `|` for "or":

| Tag | Meaning |
|---|---|
| `is:fav` | favorite |
| `is:run` | running |
| `is:due` | cleanup may delete it within 7 days |
| `p:<name>` | project directory name (shown in the project column) |
| `b:<branch>` | git branch, when the transcript has one |

Examples: `'is:fav`, `!is:run`, `'is:due | 'is:fav`, `'p:shop 'b:main redis`. The tags are the same English words in every UI language, and they do not apply in full-text mode.

**Rename** (Ctrl-R, or `cck s --rename <ID> <NAME>`; an ID prefix is enough) gives a session a new title the way Claude Code's `/rename` does: it appends one `custom-title` line to the end of the session's transcript and leaves everything already in it alone (a transcript whose last line is cut short gets a line break first). The name is put on one line (runs of whitespace become one space), trimmed, and cut to 200 characters; an empty name cancels. In the finder the search line turns into a name line (prompt `New name>`) that starts with the current title, and the list stays exactly as it is while you type; Enter saves, Esc cancels, and the finder is back on the same session with the same search. No other key works meanwhile. A **running session is refused**: Claude Code keeps its title in memory and writes it again from time to time, which would put the old one back, so use `/rename` inside that session. Writing to the transcript also updates its modified time, so the session moves to the top of the list and its cleanup countdown starts over.

**Renew** (Alt-R, or `cck s --renew [ID...]`) restarts the cleanup countdown of a session without touching what is in it. Claude Code deletes a transcript whose last modification is older than `cleanupPeriodDays`, and cck counts down from the same time, the modified time of the session's `.jsonl` file; renewing sets exactly that to now. The file is opened read-only and no byte is written, so the conversation, its size and its contents stay as they are; the session moves to the top of the list and loses its ⌛ mark. In the finder, Alt-R renews the Tab-selected sessions, or the highlighted one if none is selected, asks nothing (it changes nothing that matters), and shows `Renewed N sessions` over the list; the search, the mode and the cursor stay. Alt-R needs the terminal's Option key to send Esc+ (iTerm's default does not; Terminal.app has "Use Option as Meta key"). A running session can be renewed too: Claude Code writes to its transcript all the time anyway. From the shell, `cck s --renew <ID>...` renews those sessions (an ID prefix is enough), and `cck s --due --fav --renew` renews every session the filters keep; it prints one line per session and the total. With no IDs and no filter it refuses, and `-a` alone is not a filter, so one mistyped command never renews everything. The session-start reminder for favorites close to cleanup names this command.

**Export** (Ctrl-E, or `cck s --export <ID>...`; an ID prefix is enough) writes one Markdown file per session: a head with the title, ID, project, times and the resume command, then what you typed and what Claude replied, in order. Tool calls, tool output and thinking are left out, and so are the wrappers Claude Code adds to your messages (system reminders, slash command echoes); Claude's replies are kept as written. A summary Claude Code wrote when it compacted the conversation is kept, folded. Files are named `<start date>-<title>-<ID start>.md`; exporting the same session again replaces its file. They are readable by you only (mode 600). When cck makes `cck-export/`, it puts a `.gitignore` in it, since conversations may hold secrets and the folder may sit inside a repository; delete it to commit them. cck never changes Claude Code's files to export.

Numbered menu input: `3 5 7` or `10-15` to delete, `n` / `p` to page, `/word` to filter, `/` to clear the filter, `q` to quit.

`cck s -a -l`:

```
All projects   11 sessions in 4 projects (grouped by project, most recently active first) · 31.3M on disk

  Modified       Size  ID        Title
  ── ~/code/shop-api · 4 sessions ──
  12-07 11:27    409K  6513270e  Idempotent order API  ● running
  12-07 10:04    2.6M  d23f0824  Debug Redis lock timeouts
  12-07 06:39   14.2M  9531985d  Verify payment webhook signatures
  ── ~/notes · 2 sessions ──
  12-07 08:19    204K  a170b338  Notes on threshold signatures
```

The screenshots and examples use made-up sessions.

## Background tasks

```sh
cck tasks               # background sessions and background commands (alias: cck t)
cck t -l                # print the list and exit
```

![cck tasks: background sessions and background commands, with the waiting session previewed](docs/images/tasks-en.png)

| Key | Background session | Background command |
|---|---|---|
| Enter | open it (`claude attach <id>`) | follow its output (`tail -f`) |
| Ctrl-X | stop it if running (`claude stop`, the conversation is kept), otherwise remove it from the list (`claude rm`) | end it and the processes it started (SIGTERM, then SIGKILL after 3 s) |
| Ctrl-Y | copy the `claude attach` command | copy the `tail -f` command |
| Ctrl-R | refresh | refresh |

Tab selects several rows, Ctrl-L and Shift-↑ / Shift-↓ a range of them, as in the session list; Ctrl-X lists what it will do and asks `[y/N]` first.

- **Background sessions** are read from `~/.claude/jobs/<id>/state.json`. `●` means its process is running, `○` that it has exited. Blocked sessions come first; the preview shows what each is waiting for, the suggested reply, the task it started with and its recent activity.
- **Background commands** are found in the process table: Claude Code runs each one in a shell wrapper and writes its output to a `tasks/<id>.output` file, which the preview tails. A command whose session has exited is marked *orphan*. Only processes with that wrapper are ever signalled, and only after checking again that the pid still belongs to the same process (pids get reused).

## What gets deleted

For a session `<id>` of a project stored in `~/.claude/projects/<project>/`:

| Path | Content |
|---|---|
| `projects/<project>/<id>.jsonl` | the conversation transcript |
| `projects/<project>/<id>/` | saved tool outputs and sub-agent transcripts |
| `session-env/<id>` | session environment |
| `file-history/<id>` | file snapshots used for rewinding edits |
| `tasks/<id>` | task data, if any |

Deletion cannot be undone. Your prompt history (`~/.claude/history.jsonl`) is not touched, as the confirmation reminds you.

**Confirmation**: Ctrl-X lists what it is about to delete, then asks, e.g. `Delete 3 sessions (12M in all)? This cannot be undone [y/N]`. With 10 or more at once, a favorite among them, or a favorites file that cannot be read (then no one knows which are favorites), `y` is not enough: type the count (e.g. `12`). Anything else, Enter included, cancels. Likewise, Ctrl-O lists the favorites and asks before unmarking two or more at once; the default is no.

**Leftovers** are what remains of a session whose transcript is gone (deleted by hand, or by Claude Code's own periodic cleanup) while the other paths above are still there. They cannot be resumed. Where to see them:

- **In the finder, sorted by size (Ctrl-S)**: leftovers are mixed with the sessions by size and tagged *leftover*; sorted by time, the header only counts them.
  - The preview says why it is a leftover, lists every path that remains with its size, and shows its first prompt.
  - Each is named by its first prompt in the prompt history, or *(no transcript)* when the history has none (only its first 64 MiB are read).
  - Each belongs to the project whose `projects/<project>/` directory holds its data, or else to the project the history names. Those of no known project only show with `-a`.
- **`cck s -l`** lists them after the sessions.
- **`cck s --json`** adds a `leftovers` array with each one's `id`, `project`, `dir`, `modified`, `size` and `parts`. Their first prompts are left out: the Claude Code plugin feeds this JSON to the model, and a leftover is often a session whose transcript was deleted on purpose. For the same reason `cck s -l` shows them only in a terminal: piped or redirected, each leftover is titled *(first prompt not shown: output is not a terminal)*. When a project directory cannot be read, `leftovers` in the JSON is empty and `leftovers_unreadable` names the directory.

To delete leftovers, select them (Tab, or Ctrl-A for every row shown) and press Ctrl-X; the confirmation lists them in a section of their own. Leftovers go only when selected: deleting a session removes its own paths above, never another session's leftovers.

Running sessions are never leftovers, nor is anything changed within the last day (a session that has just started may not have written its transcript yet). Transcripts are looked for in symlinked project directories too. If `projects/` or any project directory cannot be read, or is a symlink to nothing (into a disk not mounted, say), nothing counts as a leftover, since a transcript may still be in there; the finder header and the end of `cck s -l` say so. Each leftover is looked up again right before deleting and goes whole: if any of the paths it was listed with no longer matches, all of them are kept.

Safety rules: a session is skipped if a live Claude Code process has it open (checked from `~/.claude/sessions/<pid>.json`, again right before deleting), or if its transcript changed in size or modification time since it was listed; only names that are session UUIDs directly under `projects/<project>/` are accepted; symlinks are removed as links and never followed.

## Configuration

| Variable | Effect |
|---|---|
| `CLAUDE_CONFIG_DIR` | Claude Code data directory (default `~/.claude`), same as Claude Code itself |
| `CCK_LANG` | force the UI language: `zh` or `en` |
| `CCK_CLAUDE` | the `claude` command cck runs to resume, attach, stop and remove (default `claude`) |

The `--lang zh|en` option overrides `CCK_LANG` for one run. Without either, the language comes from `LC_ALL`, `LC_MESSAGES`, then `LANG` (and on macOS the system language list): `zh*` shows Chinese, anything else English.

## Compatibility

Tested on macOS (arm64) and Linux (Debian 12, arm64) with Claude Code 2.1. On Linux, switching to running sessions and opening new tabs work inside tmux (3.0 or later); elsewhere the command is copied. If a Claude Code update changes the data format, titles may fall back to the first message; sessions that cannot be read are still listed. Please open an issue if something looks wrong.

## Roadmap

`cck` is meant to grow into a set of Claude Code utilities under one command (`cck <tool>`). Ideas and pull requests are welcome.

## License

[MIT](LICENSE)
