mod claude;
mod favorites;
mod i18n;
mod text;
mod ui;

use anyhow::Result;
use clap::{Arg, ArgAction, CommandFactory, FromArgMatches, Parser, Subcommand};
use claude::same_dir;
use claude::session::encode_project_dir;
use i18n::{Lang, lang};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

// Help text lives in `i18n` (see `localized_command`) so `--help` follows the UI language.
#[derive(Parser)]
#[command(name = "cck", version, disable_version_flag = true)]
struct Cli {
    #[arg(short = 'v', long, short_alias = 'V', action = ArgAction::Version)]
    version: (),
    /// Parsed again here only for validation; the value is read early by `lang_flag`.
    #[arg(long, global = true, value_name = "LANG", value_parser = ["zh", "en"], hide_possible_values = true)]
    lang: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(alias = "s")]
    Sessions(SessionsArgs),
    #[command(alias = "t")]
    Tasks(TasksArgs),
    /// Run by Claude Code hooks (see the plugin in the repository).
    #[command(hide = true)]
    Hook(HookArgs),
}

#[derive(clap::Args)]
struct HookArgs {
    #[arg(value_parser = ["session-start"])]
    event: String,
}

#[derive(clap::Args)]
struct TasksArgs {
    #[arg(short, long)]
    list: bool,
}

#[derive(clap::Args)]
struct SessionsArgs {
    #[arg(short, long)]
    all_projects: bool,
    #[arg(short, long, conflicts_with = "list")]
    menu: bool,
    #[arg(short, long)]
    list: bool,
    #[arg(long, value_name = "ID", conflicts_with_all = ["menu", "list", "all_projects", "search", "json"])]
    open: Option<String>,
    #[arg(long, value_name = "TEXT", conflicts_with_all = ["menu", "list"])]
    search: Option<String>,
    #[arg(long, conflicts_with = "menu")]
    json: bool,
}

fn main() -> Result<()> {
    reset_sigpipe();
    // The language must be known before clap renders help or errors, i.e. before parsing.
    let l = i18n::init(lang_flag(std::env::args_os()));
    let mut cmd = localized_command(l);
    let matches = match cmd.try_get_matches_from_mut(std::env::args_os()) {
        Ok(m) => m,
        // Options but no command (`cck --lang zh`): show the help, as plain `cck` does,
        // instead of clap's untranslated "requires a subcommand" error.
        Err(e) if e.kind() == clap::error::ErrorKind::MissingSubcommand => {
            let help = cmd.render_help();
            if std::io::stderr().is_terminal() && ui::no_color_unset() {
                eprint!("{}", help.ansi());
            } else {
                eprint!("{help}");
            }
            std::process::exit(2);
        }
        Err(e) => e.exit(),
    };
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    match cli.command {
        Command::Sessions(args) => sessions(args),
        Command::Hook(_) => {
            // Never fail: a hook must not get in the way of starting a session.
            if let Ok(model) = ui::Model::load(claude::config_dir(), PathBuf::from("/"), true) {
                ui::report::session_start(&model);
            }
            Ok(())
        }
        Command::Tasks(args) => {
            let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
            ui::tasks::run(claude::config_dir(), args.list || !interactive)
        }
    }
}

/// Finds `--lang zh|en` or `--lang=zh|en` before the full parse. Invalid values are
/// ignored here and reported by clap.
fn lang_flag(args: impl IntoIterator<Item = OsString>) -> Option<Lang> {
    let mut args = args.into_iter().skip(1);
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        if arg == "--" {
            break;
        }
        if arg == "--lang" {
            return args
                .next()
                .and_then(|v| Lang::from_flag(&v.to_string_lossy()));
        }
        if let Some(v) = arg.strip_prefix("--lang=") {
            return Lang::from_flag(v);
        }
    }
    None
}

/// The clap command with help text, headings and the help flag in language `l`.
fn localized_command(l: Lang) -> clap::Command {
    let common = |c: clap::Command| {
        c.help_template(l.help_template())
            .subcommand_help_heading(l.help_commands())
            .disable_help_flag(true)
            .arg(
                Arg::new("help")
                    .short('h')
                    .long("help")
                    .action(ArgAction::Help)
                    .help(l.help_help())
                    .display_order(100),
            )
            .mut_args(|a| a.help_heading(l.help_options()))
    };
    let root = Cli::command()
        .about(l.help_about())
        .after_help(l.help_root_after())
        .disable_help_subcommand(true)
        .mut_arg("version", |a| a.help(l.help_version()))
        .mut_arg("lang", |a| a.help(l.help_lang()).display_order(90))
        .mut_subcommand("sessions", |s| {
            common(
                s.about(l.help_sessions())
                    .after_help(l.help_sessions_keys())
                    .mut_arg("all_projects", |a| a.help(l.help_all_projects()))
                    .mut_arg("menu", |a| a.help(l.help_menu()))
                    .mut_arg("list", |a| a.help(l.help_list()))
                    .mut_arg("open", |a| a.help(l.help_open()))
                    .mut_arg("search", |a| a.help(l.help_search()))
                    .mut_arg("json", |a| a.help(l.help_json())),
            )
        })
        .mut_subcommand("tasks", |s| {
            common(
                s.about(l.help_tasks())
                    .after_help(l.help_tasks_keys())
                    .mut_arg("list", |a| a.help(l.help_list())),
            )
        });
    common(root)
}

/// Rust ignores SIGPIPE, so printing into a closed pipe (`cck s -l | head`) makes
/// `println!` panic. Restore the default action: exit quietly like other Unix tools.
fn reset_sigpipe() {
    // SAFETY: called once at startup before any other threads exist.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn sessions(args: SessionsArgs) -> Result<()> {
    let config = claude::config_dir();
    let cwd = project_cwd(&config)?;
    if let Some(id) = &args.open {
        let model = ui::Model::load(config, cwd.clone(), true)?;
        return ui::open::run(&model, id, &cwd);
    }
    let mut model = ui::Model::load(config.clone(), cwd.clone(), args.all_projects)?;
    if let Some(query) = &args.search {
        return ui::report::search(&model, query, args.json);
    }
    if args.json {
        return ui::report::print_json(&model);
    }
    if model.total() == 0 && !args.all_projects {
        let dir = config.join("projects").join(encode_project_dir(&cwd));
        eprintln!("{}", lang().no_sessions_here(&dir.display().to_string()));
        std::process::exit(1);
    }
    if let Some(err) = model.favorites.problem() {
        let path = model.favorites.path().display().to_string();
        eprintln!("{}", lang().favorites_unreadable(&path, err));
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if args.list || !interactive {
        ui::print_list(&model);
        Ok(())
    } else if args.menu {
        ui::menu::run(&mut model)
    } else {
        ui::fuzzy::run(&mut model)
    }
}

/// The directory whose project to show.
///
/// `current_dir()` resolves symlinks (on macOS `/tmp` becomes `/private/tmp`), while the
/// shell's `$PWD` keeps the path as typed. Prefer `$PWD` when it points at the same
/// directory and Claude Code has a project for it; otherwise use the resolved path.
fn project_cwd(config: &Path) -> Result<PathBuf> {
    let resolved = std::env::current_dir()?;
    let logical = std::env::var_os("PWD")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && same_dir(p, &resolved));
    let has_project = |p: &Path| config.join("projects").join(encode_project_dir(p)).is_dir();
    Ok(match logical {
        Some(p) if has_project(&p) || !has_project(&resolved) => p,
        _ => resolved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag(args: &[&str]) -> Option<Lang> {
        lang_flag(
            std::iter::once("cck")
                .chain(args.iter().copied())
                .map(OsString::from),
        )
    }

    #[test]
    fn lang_flag_forms() {
        assert_eq!(flag(&["--lang", "en", "s"]), Some(Lang::En));
        assert_eq!(flag(&["s", "-l", "--lang=zh"]), Some(Lang::Zh));
        assert_eq!(flag(&["--lang", "fr"]), None);
        assert_eq!(flag(&["--lang"]), None);
        assert_eq!(flag(&["--", "--lang", "en"]), None);
        assert_eq!(flag(&["s"]), None);
    }

    #[test]
    fn commands_are_valid() {
        localized_command(Lang::Zh).debug_assert();
        localized_command(Lang::En).debug_assert();
    }
}
