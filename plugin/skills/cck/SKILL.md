---
name: cck
description: Find, search and reopen past Claude Code sessions on this machine with the cck CLI. Use when the user wants an earlier conversation ("the session where we discussed X", "上次讨论 X 的会话", "找一下之前的对话"), wants to go back into one ("resume / open that session", "恢复/打开/进入那个会话"), asks which sessions are running, or which favorite sessions Claude Code's cleanup will delete soon.
# Only the invocations below run without asking. Claude Code matches by command
# prefix, so keep this flag order. `--export` is deliberately not listed: it writes
# whole conversations to disk, so it must ask first. `--rename` and `--renew` are not
# listed either: they write to (or touch) a transcript. Deleting needs the finder.
allowed-tools:
  - Bash(cck s --json --search:*)
  - Bash(cck s --json -l:*)
  - Bash(cck s --open:*)
  - Bash(command -v cck)
---

# Finding and reopening sessions with cck

`cck` reads Claude Code's local session data. Check that it is installed with
`command -v cck`; if it is missing, tell the user to install it from
https://github.com/YYRise/cc-toolkit and stop. The commands below need cck 0.1.6
or later; if one is rejected as unknown, ask the user to upgrade.

## Find

- **By content** (what was said): `cck s --json --search "<words>" -a`.
  A message matches when it contains every word, ignoring case. Use the few most
  distinctive words; if nothing matches, try fewer words, synonyms, or the other
  language (the user may have written in Chinese or English).
- **By title, recency, size**: `cck s --json -l -a`.
- Leave out `-a` to stay in the current directory's project.
- **Narrow it with filters** (cck 0.2.0 or later; all given filters must match): put
  them after the mode flags, keeping the order above, e.g.
  `cck s --json -l --since 1d` or `cck s --json --search "<words>" --project shop`.
  `--since` / `--before` take `<N>h`, `<N>d`, `<N>w` or a date `YYYY-MM-DD`;
  `--project <text>` matches the project path (and implies `-a`); `--fav`,
  `--running`, `--due` (cleanup within 7 days) and `--branch <text>` stay in the
  current project unless you add `-a`.
  Prefer them to fetching everything and filtering yourself ("what did I do
  yesterday", "which favorites will be deleted soon", "sessions on branch x").
  They cannot be combined with `--open` or `--export`. With no match, `-l` exits 1
  with a message; `--json` prints an empty `sessions` list.

Each session in `sessions` has: `id`, `title`, `project`, `dir`, `branch` (git
branch, null if unknown), `modified`
(local time), `size` (bytes), `running`, `favorite`, `days_left` (days until Claude
Code's `cleanupPeriodDays` cleanup may delete it); search results add `matches` and
up to three `snippets` (`role`, `text`).

The list also has `leftovers`: data of sessions whose transcript is gone (`id`,
`project`, `dir`, `modified`, `size`, `parts`; no title or prompt). They cannot be
resumed or opened; mention them only when the user asks about disk space or cleaning
up, and point to Ctrl-S, then Ctrl-X, in `cck s` to delete them. When the list has
`leftovers_unreadable` (a directory), leftovers could not be looked for, as that
directory cannot be read: an empty `leftovers` then does not mean there are none.

Show the user a short table, not the JSON: the first 8 characters of the id,
title, project, modified, running/favorite, and for a search the snippet that
matched. Answer in the user's language.

## Pick

When the user wants to open a session and more than one fits, let them pick with
the AskUserQuestion tool instead of asking them to type an id:

- One option per session, the most likely first, at most 4. Label: the title
  (shortened if long). Description: id prefix, project, modified, running or
  favorite, and for a search a few words of the matched snippet.
- The tool adds an "Other" choice by itself, for typing something else; do not add
  one.
- More than 4 fit: show the table of all of them, and offer the 4 most likely in
  the question (or ask the user to narrow the search first).
- Exactly one fits and the user asked to open it: open it without asking.
- The user only asked to find: show the table; offer the same question only if
  opening one is a likely next step.

If AskUserQuestion is not available (a non-interactive `claude -p` run), list the
candidates as text and ask for the id instead.

## Open

Run `cck s --open <id>` (an id prefix of 8+ characters is enough) and act on what it
prints. For a session of the current directory it tries to switch in place by typing
`/resume <id>` into this terminal (tmux or iTerm only, and only if the input box is
empty); this needs the next cck release after 0.2.0. If the user asks for a new tab
instead, run `cck s --open <id> --new-tab` (flag after the id).

- "Typed /resume ... switches when this reply ends": the switch is queued and happens
  once your reply is finished. Tell the user so and end your reply; do not start more
  work, and do not type the command again.
- "... is the current session": nothing to do; say so.
- `/resume <id>` with "could not be typed in for you": the session belongs to this
  directory but typing was not possible (other terminal, text in the input box, an
  error). Tell the user to type that line into Claude Code (it is on the clipboard
  when it says so); you cannot run slash commands.
- It opened a new tab (an iTerm tab, or a tmux window when you run inside tmux), or
  switched to the tab or tmux pane the session runs in: say so.
- Neither iTerm nor tmux: it printed the command (and copied it); give it to the
  user.
- It failed because the session is running but its tab was not found: tell the
  user where it runs (pid, terminal) instead of opening it again. If it says to
  run a command outside tmux (attaching from inside would nest tmux), give the
  user that command.

Never run `claude --resume` or `claude attach` yourself: it would start a nested
Claude Code inside your shell.

## Rename

Only when the user explicitly asks to rename a session: `cck s --rename <id> <new
name>` (an id prefix is enough; the words after the id are the name). It appends one
title line to the session's transcript, as `/rename` does, so expect a permission
prompt; never run it on your own initiative. A running session is refused: cck says
to use `/rename` inside it, which you cannot run; tell the user to type it. Needs
cck 0.2.3 or later.

## Renew

Only when the user explicitly asks to renew sessions (or answers the session-start
reminder about favorites near cleanup with "yes, renew them"): `cck s --renew <id>...`,
or `cck s --due --fav --renew` for every favorite about to be cleaned up. It sets the
transcript's modified time to now, which restarts Claude Code's cleanup clock; the
content is not changed. It touches files under `~/.claude`, so expect a permission
prompt; never run it on your own initiative. With no ids and no filter it refuses.
Needs cck 0.2.4 or later.

## Export

Only when the user explicitly asks to export sessions: `cck s --export <id>...`
(`--to <dir>` for another directory). It writes whole conversations, which may hold
secrets, to disk, so expect a permission prompt; never run it on your own initiative
or to a directory the user did not name.

## Do not

- Export sessions unprompted, delete sessions, stop background tasks or edit files under `~/.claude`. Deleting
  is for the user, in `cck s` (Ctrl-X, which asks first).
- Change `cleanupPeriodDays` unless the user asks. To keep sessions longer, suggest
  raising it in `~/.claude/settings.json` (e.g. 3650); continuing a session also
  restarts its clock, and so does `cck s --renew` (when the user asks for it).
