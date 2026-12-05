mod claude;
mod i18n;
mod text;
mod ui;

use anyhow::Result;
use clap::{Parser, Subcommand};
use claude::session::encode_project_dir;
use i18n::lang;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

/// Claude Code toolkit.
#[derive(Parser)]
#[command(name = "cck", version, about, disable_version_flag = true)]
struct Cli {
    /// Print version
    #[arg(short = 'v', long, short_alias = 'V', action = clap::ArgAction::Version)]
    version: (),
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Browse, search and delete local sessions (what /resume lists)
    #[command(visible_alias = "s")]
    Sessions(SessionsArgs),
}

#[derive(clap::Args)]
struct SessionsArgs {
    /// List sessions of every project, grouped by project
    #[arg(short, long)]
    all_projects: bool,
    /// Use the numbered menu instead of the fuzzy finder
    #[arg(short, long, conflicts_with = "list")]
    menu: bool,
    /// Print the list and exit (also the default when output is not a terminal)
    #[arg(short, long)]
    list: bool,
}

fn main() -> Result<()> {
    reset_sigpipe();
    let cli = Cli::parse();
    match cli.command {
        Command::Sessions(args) => sessions(args),
    }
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
    let mut model = ui::Model::load(config.clone(), cwd.clone(), args.all_projects)?;
    if model.total() == 0 && !args.all_projects {
        let dir = config.join("projects").join(encode_project_dir(&cwd));
        eprintln!("{}", lang().no_sessions_here(&dir.display().to_string()));
        std::process::exit(1);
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

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}
