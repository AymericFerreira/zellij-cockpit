//! cockpit-setup: set up zellij and Claude Code for the cockpit, in one command.
//!
//! ```text
//! cockpit-setup             show the changes, ask once, then write them
//! cockpit-setup --yes       write them without asking
//! cockpit-setup --dry-run   only show the changes
//! ```
//!
//! It adds the cockpit layout and theme, sets `default_layout`, `theme`, and the
//! Alt t and Alt r keys in the zellij config, merges the PR tag hooks into Claude Code's
//! settings.json, and links cockpit-tree and cockpit-restart into ~/.local/bin.
//! Each changed file is backed up first. A second run finds nothing to do.

use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use colored::Colorize;

use zellij_cockpit::process;
use zellij_cockpit::setup::{self, Plan, apply, paths::Env};

const USAGE: &str = "\
Usage: cockpit-setup [--dry-run] [--yes]

Sets up zellij and Claude Code for zellij-cockpit:
  - the cockpit layout (the top bar) and default_layout \"cockpit\"
  - the cockpit theme and theme \"cockpit\"
  - Alt t to open cockpit-tree in a floating pane
  - Alt r to open the PR that is ready to merge
  - the Claude Code hooks of the PR tags, merged into settings.json
  - links to cockpit-tree and cockpit-restart in ~/.local/bin

It shows each change as a diff, then asks once.
It backs up each file before it changes it, and keeps what you already have.

Options:
  -n, --dry-run   show the changes, write nothing
  -y, --yes       write the changes without asking
  -h, --help      show this help
";

/// The oldest zellij the cockpit runs on.
const MIN_ZELLIJ: (u32, u32) = (0, 46);

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let mut dry_run = false;
    let mut yes = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-n" | "--dry-run" => dry_run = true,
            "-y" | "--yes" => yes = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!("cockpit-setup: unknown argument {other:?}\n\n{USAGE}");
                return 2;
            }
        }
    }
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    colored::control::set_override(color);

    let env = match Env::from_process() {
        Ok(env) => env,
        Err(e) => {
            eprintln!("cockpit-setup: {e}");
            return 1;
        }
    };
    let mut plan = setup::plan(&env);
    plan.notes.extend(tool_notes(&env));

    println!("{}", "cockpit-setup".bold());
    if let Some(path) = &plan.zellij_config {
        println!("  zellij config:         {}", env.show(path));
    }
    if let Some(path) = &plan.claude_settings {
        println!("  Claude Code settings:  {}", env.show(path));
    }
    println!();

    print_list("Already set up:", &plan.done, |s| s.normal());
    print_list("Could not do:", &plan.refused, |s| s.red());
    print_list("Left for you:", &plan.notes, |s| s.yellow());

    if !plan.missing_binaries.is_empty() {
        let missing: Vec<String> = plan.missing_binaries.iter().map(|p| env.show(p)).collect();
        print_list("Missing binaries:", &missing, |s| s.red());
        println!("Install them first: `just install` in a checkout of zellij-cockpit.\n");
    }

    let failed = !plan.refused.is_empty();
    if plan.is_empty() {
        println!("Nothing to do: cockpit is already set up.");
        return i32::from(failed);
    }

    print_changes(&env, &plan);

    if dry_run {
        println!("Dry run: nothing was written.");
        return 0;
    }
    if !plan.missing_binaries.is_empty() {
        println!("Nothing was written.");
        return 1;
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            println!("Nothing was written. Run cockpit-setup --yes to apply without a question.");
            return 1;
        }
        let question = match plan.files.len() + plan.links.len() {
            1 => "Apply this change?".to_string(),
            count => format!("Apply these {count} changes?"),
        };
        print!("{question} Each changed file is backed up first. [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        if !matches!(answer.trim(), "y" | "Y" | "yes" | "Yes") {
            println!("Nothing was written.");
            return 1;
        }
    }

    if let Err(e) = write(&env, &plan) {
        eprintln!("{} {e}", "cockpit-setup stopped:".red());
        return 1;
    }

    println!();
    println!("{}", "Done.".green().bold());
    println!("Next:");
    println!(
        "  1. Start a new zellij session: `zellij`. A session that runs now keeps its old layout."
    );
    println!(
        "  2. zellij asks for the bar's permissions the first time: focus the bar and press y."
    );
    println!("  3. Claude Code conversations that run now may need a restart to load the hooks.");
    i32::from(failed)
}

fn print_list(title: &str, items: &[String], paint: impl Fn(&str) -> colored::ColoredString) {
    if items.is_empty() {
        return;
    }
    println!("{}", title.bold());
    for item in items {
        println!("  - {}", paint(item));
    }
    println!();
}

fn print_changes(env: &Env, plan: &Plan) {
    println!("{}", "Changes:".bold());
    for change in &plan.files {
        let verb = if change.before.is_some() {
            "change"
        } else {
            "create"
        };
        println!(
            "  {verb} {}: {}",
            env.show(&change.path),
            change.what.join(", ")
        );
    }
    for link in &plan.links {
        println!(
            "  link {} -> {}",
            env.show(&link.link),
            env.show(&link.target)
        );
    }
    println!();
    for change in &plan.files {
        for line in setup::diff(env, change).lines() {
            let painted = if line.starts_with("+++") || line.starts_with("---") {
                line.bold()
            } else if line.starts_with('+') {
                line.green()
            } else if line.starts_with('-') {
                line.red()
            } else if line.starts_with("@@") {
                line.cyan()
            } else {
                line.normal()
            };
            println!("{painted}");
        }
        println!();
    }
}

/// Write every change. Each file is checked again first, so nothing is written when one
/// of them changed since the plan read it.
fn write(env: &Env, plan: &Plan) -> Result<(), String> {
    for change in &plan.files {
        apply::check_unchanged(change)?;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    for change in &plan.files {
        let backup = apply::write_file(change, &stamp)?;
        match backup {
            Some(backup) => println!(
                "Changed {}. The old file is in {}",
                env.show(&change.path),
                env.show(&backup)
            ),
            None => println!("Created {}", env.show(&change.path)),
        }
    }
    for link in &plan.links {
        apply::make_link(link)?;
        println!(
            "Linked {} -> {}",
            env.show(&link.link),
            env.show(&link.target)
        );
    }
    Ok(())
}

/// Notes about the tools the cockpit needs: zellij 0.46 or newer, and gh for the PR tags.
fn tool_notes(env: &Env) -> Vec<String> {
    let mut notes = Vec::new();
    match process::run("zellij", &["--version"], Duration::from_secs(5)) {
        Ok(out) => {
            let version = out.split_whitespace().nth(1).unwrap_or("").to_string();
            let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
            let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
            if found < MIN_ZELLIJ {
                notes.push(format!(
                    "zellij {version} is older than 0.46. This cockpit needs 0.46 or newer. \
                     For an older zellij, use cockpit v0.2.0."
                ));
            }
        }
        Err(_) => {
            notes.push("zellij is not on your PATH. Install zellij 0.46 or newer.".to_string())
        }
    }
    let gh = env
        .path
        .as_ref()
        .is_some_and(|p| std::env::split_paths(p).any(|d| d.join("gh").is_file()));
    if !gh {
        notes.push(
            "gh is not on your PATH. The PR tags need the GitHub CLI, logged in: gh auth login."
                .to_string(),
        );
    }
    notes
}
