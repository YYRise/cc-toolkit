---
name: cck
description: Find, search and reopen past Claude Code sessions on this machine with the cck CLI. Use when the user wants an earlier conversation ("the session where we discussed X", "上次讨论 X 的会话", "找一下之前的对话"), wants to go back into one ("resume / open that session", "恢复/打开/进入那个会话"), asks which sessions are running, or which favorite sessions Claude Code's cleanup will delete soon.
# Read-only commands: non-interactive `cck s` only lists, searches and opens
# sessions; deleting needs the finder (a terminal) and a confirmation.
allowed-tools:
  - Bash(cck s:*)
  - Bash(command -v cck)
---

# Finding and reopening sessions with cck

`cck` reads Claude Code's local session data. Check that it is installed with
`command -v cck`; if it is missing, tell the user to install it from
https://github.com/YYRise/cc-toolkit and stop. The commands below need cck 0.1.6
or later; if one is rejected as unknown, ask the user to upgrade.

## Find

- **By content** (what was said): `cck s --search "<words>" -a --json`.
  A message matches when it contains every word, ignoring case. Use the few most
  distinctive words; if nothing matches, try fewer words, synonyms, or the other
  language (the user may have written in Chinese or English).
- **By title, recency, size**: `cck s -l -a --json`.
- Leave out `-a` to stay in the current directory's project.

Each session in `sessions` has: `id`, `title`, `project`, `dir`, `modified`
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
prints:

- `/resume <id>`: the session belongs to this directory. Tell the user to type that
  line into Claude Code; you cannot run slash commands.
- It opened a new tab (an iTerm tab, or a tmux window when you run inside tmux), or
  switched to the tab or tmux pane the session runs in: say so.
- Neither iTerm nor tmux: it printed the command (and copied it); give it to the
  user.
- It failed because the session is running but its tab was not found: tell the
  user where it runs (pid, terminal) instead of opening it again. If it says the
  session runs in another tmux server, give the user the command it printed, to
  run outside tmux.

Never run `claude --resume` or `claude attach` yourself: it would start a nested
Claude Code inside your shell.

## Do not

- Delete sessions, stop background tasks or edit files under `~/.claude`. Deleting
  is for the user, in `cck s` (Ctrl-X, which asks first).
- Change `cleanupPeriodDays` unless the user asks. To keep sessions longer, suggest
  raising it in `~/.claude/settings.json` (e.g. 3650); continuing a session also
  restarts its clock.
