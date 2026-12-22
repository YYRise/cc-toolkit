mod claude;
mod favorites;
mod i18n;
mod init;
mod text;
mod ui;

use anyhow::{Result, bail};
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
    #[command(flatten)]
    globals: Globals,
    #[command(subcommand)]
    command: Command,
}

/// The command line without hidden commands, which is what `cck completions`
/// describes: clap_complete would offer hidden subcommands too.
#[derive(Parser)]
#[command(name = "cck", version, disable_version_flag = true)]
struct PublicCli {
    #[command(flatten)]
    globals: Globals,
    #[command(subcommand)]
    command: PublicCommand,
}

#[derive(clap::Args)]
struct Globals {
    #[arg(short = 'v', long, short_alias = 'V', action = ArgAction::Version)]
    version: (),
    /// Parsed again here only for validation; the value is read early by `lang_flag`.
    #[arg(long, global = true, value_name = "LANG", value_parser = ["zh", "en"], hide_possible_values = true)]
    lang: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Public(PublicCommand),
    /// Run by Claude Code hooks (see the plugin in the repository).
    #[command(hide = true)]
    Hook(HookArgs),
}

/// The aliases `s` and `t` are added by `localize`.
#[derive(Subcommand)]
enum PublicCommand {
    Sessions(Box<SessionsArgs>),
    Tasks(TasksArgs),
    Completions(CompletionsArgs),
    Init(InitArgs),
}

#[derive(clap::Args)]
struct InitArgs {
    shell: init::Shell,
}

#[derive(clap::Args)]
struct CompletionsArgs {
    shell: clap_complete::Shell,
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
    #[arg(long, value_name = "ID", conflicts_with_all = ["menu", "list", "all_projects", "search", "json", "project", "since", "before", "fav", "running", "due", "branch", "renew"])]
    open: Option<String>,
    #[arg(long, requires = "open")]
    new_tab: bool,
    #[arg(long, value_names = ["ID", "NAME"], num_args = 2.., conflicts_with_all = ["menu", "list", "all_projects", "open", "export", "search", "json", "project", "since", "before", "fav", "running", "due", "branch", "renew"])]
    rename: Vec<String>,
    #[arg(long, value_name = "ID", num_args = 0.., conflicts_with_all = ["menu", "list", "open", "rename", "search", "json", "export"])]
    renew: Option<Vec<String>>,
    #[arg(long, value_name = "TEXT", conflicts_with_all = ["menu", "list"])]
    search: Option<String>,
    #[arg(long, conflicts_with = "menu")]
    json: bool,
    #[arg(long, value_name = "ID", num_args = 1.., conflicts_with_all = ["menu", "list", "open", "rename", "search", "json", "project", "since", "before", "fav", "running", "due", "branch", "renew"])]
    export: Vec<String>,
    #[arg(long, value_name = "DIR", requires = "export")]
    to: Option<PathBuf>,
    #[arg(long, value_name = "TEXT")]
    project: Option<String>,
    #[arg(long, value_name = "WHEN", value_parser = ui::filter::parse_when_arg)]
    since: Option<ui::filter::When>,
    #[arg(long, value_name = "WHEN", value_parser = ui::filter::parse_when_arg)]
    before: Option<ui::filter::When>,
    #[arg(long)]
    fav: bool,
    #[arg(long)]
    running: bool,
    #[arg(long)]
    due: bool,
    #[arg(long, value_name = "TEXT")]
    branch: Option<String>,
}

impl SessionsArgs {
    fn filters(&self) -> ui::filter::Filters {
        ui::filter::Filters {
            project: self.project.clone(),
            since: self.since.clone(),
            before: self.before.clone(),
            fav: self.fav,
            running: self.running,
            due: self.due,
            branch: self.branch.clone(),
        }
    }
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
        Command::Public(PublicCommand::Sessions(args)) => sessions(*args),
        Command::Public(PublicCommand::Completions(args)) => {
            // Localized: descriptions in the script follow the UI language.
            let mut public = public_command(l);
            clap_complete::generate(args.shell, &mut public, "cck", &mut std::io::stdout());
            Ok(())
        }
        Command::Public(PublicCommand::Init(args)) => {
            print!("{}", init::script(args.shell));
            Ok(())
        }
        Command::Hook(_) => {
            // Never fail: a hook must not get in the way of starting a session.
            if let Ok(model) = ui::Model::load(claude::config_dir(), PathBuf::from("/"), true) {
                ui::report::session_start(&model);
            }
            Ok(())
        }
        Command::Public(PublicCommand::Tasks(args)) => {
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
    localize(Cli::command(), l, false)
}

/// `localized_command` without the hidden commands, for `cck completions`.
fn public_command(l: Lang) -> clap::Command {
    localize(PublicCli::command(), l, true)
}

/// Puts the help text in language `l` on `root` (`Cli` or `PublicCli`). Aliases are
/// hidden, as `--help` names them in the user's language, unless `visible_aliases`:
/// clap_complete leaves hidden aliases out of its scripts.
fn localize(root: clap::Command, l: Lang, visible_aliases: bool) -> clap::Command {
    let alias = |c: clap::Command, a: &'static str| {
        if visible_aliases {
            c.visible_alias(a)
        } else {
            c.alias(a)
        }
    };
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
    let root = root
        .about(l.help_about())
        .after_help(l.help_root_after())
        .disable_help_subcommand(true)
        .mut_arg("version", |a| a.help(l.help_version()))
        .mut_arg("lang", |a| a.help(l.help_lang()).display_order(90))
        .mut_subcommand("sessions", |s| {
            common(
                alias(s, "s")
                    .about(l.help_sessions())
                    .after_help(l.help_sessions_keys())
                    .mut_arg("all_projects", |a| a.help(l.help_all_projects()))
                    .mut_arg("menu", |a| a.help(l.help_menu()))
                    .mut_arg("list", |a| a.help(l.help_list()))
                    .mut_arg("open", |a| a.help(l.help_open()))
                    .mut_arg("new_tab", |a| a.help(l.help_new_tab()))
                    .mut_arg("rename", |a| a.help(l.help_rename()))
                    .mut_arg("renew", |a| a.help(l.help_renew()))
                    .mut_arg("search", |a| a.help(l.help_search()))
                    .mut_arg("json", |a| a.help(l.help_json()))
                    .mut_arg("export", |a| a.help(l.help_export()))
                    .mut_arg("to", |a| a.help(l.help_to()))
                    .mut_arg("project", |a| a.help(l.help_project()))
                    .mut_arg("since", |a| a.help(l.help_since()))
                    .mut_arg("before", |a| a.help(l.help_before()))
                    .mut_arg("fav", |a| a.help(l.help_fav()))
                    .mut_arg("running", |a| a.help(l.help_running()))
                    .mut_arg("due", |a| a.help(l.help_due()))
                    .mut_arg("branch", |a| a.help(l.help_branch())),
            )
        })
        .mut_subcommand("tasks", |s| {
            common(
                alias(s, "t")
                    .about(l.help_tasks())
                    .after_help(l.help_tasks_keys())
                    .mut_arg("list", |a| a.help(l.help_list())),
            )
        })
        .mut_subcommand("completions", |s| {
            // After `common`, which files every argument under "Options". The help text
            // names the shells, so hide clap's untranslated "[possible values: ...]".
            common(
                s.about(l.help_completions())
                    .after_help(l.help_completions_install()),
            )
            .mut_arg("shell", |a| {
                a.help(l.help_shell())
                    .help_heading(l.help_arguments())
                    .hide_possible_values(true)
            })
        })
        .mut_subcommand("init", |s| {
            common(s.about(l.help_init()).after_help(l.help_init_install())).mut_arg("shell", |a| {
                a.help(l.help_init_shell())
                    .help_heading(l.help_arguments())
                    .hide_possible_values(true)
            })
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
        return ui::open::run(&model, id, &cwd, args.new_tab);
    }
    if let [id, name @ ..] = args.rename.as_slice() {
        let model = ui::Model::load(config, cwd, true)?;
        return ui::open::rename(&model, id, &name.join(" "));
    }
    if let Some(ids) = &args.renew {
        let filters = args.filters();
        if !ids.is_empty() {
            if filters.any() {
                bail!("{}", lang().renew_ids_and_filters());
            }
            let model = ui::Model::load(config, cwd, true)?;
            return ui::open::renew(&model, ids);
        }
        // Without IDs the filters pick the sessions; -a alone picks nothing, so it
        // does not count: renewing a whole machine must never be one flag away.
        if !filters.any() {
            bail!("{}", lang().renew_needs_target());
        }
        let all = args.all_projects || args.project.is_some();
        let model = ui::Model::load_filtered(config, cwd, all, filters)?;
        return ui::open::renew(&model, ids);
    }
    if !args.export.is_empty() {
        let model = ui::Model::load(config, cwd, true)?;
        return ui::export::run(&model, &args.export, args.to.as_deref());
    }
    let filters = args.filters();
    let filtered = filters.any();
    // --project names a project anywhere: look in all of them.
    let all = args.all_projects || args.project.is_some();
    let mut model = ui::Model::load_filtered(config.clone(), cwd.clone(), all, filters)?;
    if let Some(query) = &args.search {
        return ui::report::search(&model, query, args.json);
    }
    // The list, the finder and JSON show leftovers; the menu does not. Leftovers have
    // no time, favorite or branch to filter by, so filters leave them out.
    if !args.menu && !filtered {
        model.load_leftovers();
    }
    if args.json {
        return ui::report::print_json(&model);
    }
    if filtered && model.total() == 0 {
        eprintln!("{}", lang().no_sessions_match());
        std::process::exit(1);
    }
    if model.total() == 0 && model.leftovers.is_empty() && !all {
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
        // Only leftovers: open the list by size, the one that shows them.
        if model.total() == 0 {
            model.sort = ui::Sort::Size;
        }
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
        for l in [Lang::Zh, Lang::En] {
            localized_command(l).debug_assert();
            public_command(l).debug_assert();
        }
    }

    /// `cck completions` must offer every command a user can type, and only those.
    #[test]
    fn public_command_is_the_cli_without_hidden_commands() {
        // Visible commands with all their aliases, by name.
        let visible = |c: &clap::Command| {
            let mut v: Vec<(String, Vec<String>)> = c
                .get_subcommands()
                .filter(|s| !s.is_hide_set())
                .map(|s| {
                    let aliases = s.get_all_aliases().map(String::from).collect();
                    (s.get_name().to_string(), aliases)
                })
                .collect();
            v.sort();
            v
        };
        let public = public_command(Lang::En);
        assert!(public.get_subcommands().all(|s| !s.is_hide_set()));
        assert_eq!(visible(&public), visible(&localized_command(Lang::En)));
        // clap_complete leaves hidden aliases out.
        for s in public.get_subcommands() {
            let hidden = s.get_all_aliases().count() - s.get_visible_aliases().count();
            assert_eq!(hidden, 0, "{}", s.get_name());
        }
    }
}
