mod claude;
mod i18n;
mod text;

use anyhow::Result;
use clap::{Parser, Subcommand};
use claude::running::running_session_ids;
use claude::session::{self, Group, Scope};
use i18n::lang;
use std::path::Path;
use text::{human_size, pad_left, pad_right, short_time, truncate};

/// Claude Code toolkit.
#[derive(Parser)]
#[command(name = "cck", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List local sessions (what /resume lists)
    #[command(visible_alias = "s")]
    Sessions(SessionsArgs),
}

#[derive(clap::Args)]
struct SessionsArgs {
    /// List sessions of every project, grouped by project
    #[arg(short, long)]
    all_projects: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Sessions(args) => sessions(args),
    }
}

fn sessions(args: SessionsArgs) -> Result<()> {
    let config = claude::config_dir();
    let cwd = std::env::current_dir()?;
    let scope = if args.all_projects {
        Scope::All
    } else {
        Scope::Project(cwd.clone())
    };
    let list = session::load(&config, &scope)?;
    if list.is_empty() && !args.all_projects {
        let dir = config
            .join("projects")
            .join(session::encode_project_dir(&cwd));
        eprintln!("{}", lang().no_sessions_here(&dir.display().to_string()));
        std::process::exit(1);
    }
    let total = list.len();
    let groups = session::group_by_project(list);
    print_list(&config, &groups, total, args.all_projects);
    Ok(())
}

fn print_list(config: &Path, groups: &[Group], total: usize, all: bool) {
    let l = lang();
    let running = running_session_ids(config);
    let header = match groups.first() {
        Some(g) if !all => project_label(g),
        _ => l.all_projects().to_string(),
    };
    println!("{header}   {}", l.list_summary(total, groups.len(), all));
    println!();
    println!(
        "  {}  {}  {}  {}",
        pad_right(l.col_modified(), 11),
        pad_left(l.col_size(), 6),
        pad_right("ID", 8),
        l.col_title()
    );
    for g in groups {
        if all {
            println!("  {}", l.group_header(&project_label(g), g.sessions.len()));
        }
        for s in &g.sessions {
            let title = if s.title.is_empty() {
                l.no_content()
            } else {
                &s.title
            };
            let mark = if running.contains(&s.id) {
                format!("  ● {}", l.running())
            } else {
                String::new()
            };
            println!(
                "  {}  {}  {}  {}{mark}",
                short_time(s.modified),
                pad_left(&human_size(s.size), 6),
                &s.id[..8],
                truncate(title, 60)
            );
        }
    }
}

/// Human label for a project: its real cwd with `~` for home; desktop-app scratch
/// workspaces shortened; falls back to the encoded directory name.
fn project_label(g: &Group) -> String {
    let home = claude::home_dir();
    let Some(cwd) = &g.cwd else {
        return g.project_dir.clone();
    };
    let path = Path::new(cwd);
    if cwd.contains("/Library/Application Support/Claude/scratch-workspaces/") {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return format!("{} {name}", lang().desktop_scratch());
    }
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => cwd.clone(),
    }
}
