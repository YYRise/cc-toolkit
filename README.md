# cc-toolkit

English | [简体中文](README.zh-CN.md)

`cck` is a small toolkit for Claude Code users. Its first tool, `cck sessions`, lets you browse, search and delete the local conversations that `/resume` lists — something Claude Code itself has no command for.

> Unofficial community tool, not affiliated with Anthropic. It reads Claude Code's local data files, whose format is internal and may change between versions.

## Features

- **Fuzzy finder** — type to search titles, IDs and project names; a preview pane shows the first messages of the highlighted session; Tab to select several, Enter to delete.
- **Numbered menu** (`--menu`) — pick by number or range (`3 5 10-12`), `/word` to filter. Works in any terminal.
- **All projects at once** (`--all-projects`) — grouped by project, most recently active first, labelled with each project's real directory.
- **Safe by default** — running sessions are marked and never deleted; every delete lists what will go and asks `[y/N]` (default No); nothing is deleted when output is piped.
- **Chinese / English UI** (including `--help`), following the system locale; switch with `--lang`.
- A single self-contained binary for macOS and Linux, no runtime dependencies. Loads 150 sessions (1.6 GB of transcripts) in under a second.

## Install

**Prebuilt binary** (macOS / Linux, x86_64 / arm64): download the archive for your platform from [Releases](https://github.com/YYRise/cc-toolkit/releases), then put `cck` on your `PATH`:

```sh
tar -xzf cck-*.tar.gz
mv cck ~/.local/bin/        # or /usr/local/bin
```

**From source** (Rust 1.91+):

```sh
cargo install --git https://github.com/YYRise/cc-toolkit
```

## Usage

```sh
cck sessions            # sessions of the project in the current directory (alias: cck s)
cck s -a                # every project, grouped by project
cck s -m                # numbered menu instead of the fuzzy finder
cck s -l                # print the list and exit (default when output is not a terminal)
cck --lang en s         # English UI for this run (zh or en)
cck -v                  # version
```

Fuzzy finder keys:

| Key | Action |
|---|---|
| typing | filter |
| ↑ ↓ | move |
| Tab | select / unselect (multi-select) |
| Enter | delete the selected sessions, or the highlighted one if none is selected (asks first) |
| Esc | quit |

Numbered menu input: `3 5 7` or `10-15` to delete, `n` / `p` to page, `/word` to filter, `/` to clear the filter, `q` to quit.

```
All projects   152 sessions in 33 projects (grouped by project, most recently active first)

  Modified       Size  ID        Title
  ── ~/work/my-app · 39 sessions ──
  12-05 15:48    2.3M  17e3cf9f  Fix flaky login test  ● running
  12-05 11:11    1.1M  cdb0bf1f  Add JSON column constraints
  ── ~/notes · 4 sessions ──
  12-04 20:39    1.0M  3b892090  Weekly summary draft
```

## What gets deleted

For a session `<id>` of a project stored in `~/.claude/projects/<project>/`:

| Path | Content |
|---|---|
| `projects/<project>/<id>.jsonl` | the conversation transcript |
| `projects/<project>/<id>/` | saved tool outputs and sub-agent transcripts |
| `session-env/<id>` | session environment |
| `file-history/<id>` | file snapshots used for rewinding edits |
| `tasks/<id>` | task data, if any |

Deletion cannot be undone. Your prompt history (`~/.claude/history.jsonl`) is not touched.

Safety rules: a session is skipped if a live Claude Code process has it open (checked from `~/.claude/sessions/<pid>.json`, again right before deleting); only names that are session UUIDs directly under `projects/<project>/` are accepted; symlinks are removed as links and never followed.

## Configuration

| Variable | Effect |
|---|---|
| `CLAUDE_CONFIG_DIR` | Claude Code data directory (default `~/.claude`), same as Claude Code itself |
| `CCK_LANG` | force the UI language: `zh` or `en` |

The `--lang zh|en` option overrides `CCK_LANG` for one run. Without either, the language comes from `LC_ALL`, `LC_MESSAGES`, then `LANG` (and on macOS the system language list): `zh*` shows Chinese, anything else English.

## Compatibility

Tested on macOS (arm64) and Linux (Debian 12, arm64) with Claude Code 2.1. If a Claude Code update changes the data format, titles may fall back to the first message; sessions that cannot be read are still listed. Please open an issue if something looks wrong.

## Roadmap

`cck` is meant to grow into a set of Claude Code utilities under one command (`cck <tool>`). Ideas and pull requests are welcome.

## License

[MIT](LICENSE)
