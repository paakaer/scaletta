//! `scaletta update`, and the line that says when a new version is out.

use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Args;
use console::Term;
use dialoguer::Confirm;
use dialoguer::theme::ColorfulTheme;
use scaletta_core::{Paths, load_section, unix_now, write_atomic};
use scaletta_update::notice::{self, LastCheck, Settings};
use scaletta_update::{Install, InstallKind, Releases, current_version, install_kind, target};

use crate::ui;

/// How long `scaletta update` waits for GitHub, download included.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the daily look for a new version may hold up a command. It is
/// skipped silently when GitHub does not answer in time.
const NOTICE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Only say whether a newer version is out; install nothing.
    #[arg(long)]
    check: bool,

    /// Install without asking first. Needed when nobody is at the keyboard.
    #[arg(long)]
    yes: bool,
}

pub fn run(args: UpdateArgs) -> Result<()> {
    let current = current_version();
    let releases = Releases::new(UPDATE_TIMEOUT);
    let latest = ui::while_waiting("Looking for a new version...", || releases.latest())?;

    if latest.version <= current {
        println!(
            "{}",
            ui::success(&format!("scaletta {current} is the newest version."))
        );
        return Ok(());
    }
    println!(
        "{}",
        ui::heading(&format!(
            "scaletta {} is out. You have {current}.",
            latest.version
        ))
    );
    println!("What changed: {}", ui::link(&latest.page));
    if args.check {
        println!("Run {} to install it.", ui::link("scaletta update"));
        return Ok(());
    }

    // `canonicalize` follows links, so a link to scaletta keeps working and
    // the file it points to is the one replaced.
    let program = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .context("could not find where scaletta is installed")?;
    refuse_builds(&program)?;
    let Some(target) = target() else {
        return Err(scaletta_update::Error::UnsupportedMachine.into());
    };

    // Before the download, so a missing permission is reported at once.
    let install = Install::prepare(&program)?;
    if !args.yes && !confirmed(&format!("Install scaletta {}?", latest.version))? {
        println!("Nothing was changed.");
        return Ok(());
    }

    let contents = ui::while_waiting(
        &format!("Downloading scaletta {}...", latest.version),
        || releases.download(&latest, target),
    )?;
    install.finish(&contents, latest.version)?;
    println!(
        "{}",
        ui::success(&format!(
            "Updated {} to scaletta {}.",
            program.display(),
            latest.version
        ))
    );
    login_advice(&program);
    Ok(())
}

/// Asks the version just installed whether the saved login has every
/// permission it uses, and passes on what it says. Only the new version
/// knows its permissions, so it is run rather than this one asked.
///
/// Spotify shows a person every new permission to approve, so a login
/// cannot gain one by itself; the most scaletta can do is say so now,
/// instead of at the next scheduled run. Any failure is silent: the update
/// itself has worked.
fn login_advice(program: &Path) {
    let Ok(output) = Command::new(program)
        .args(["auth", "status", "--permissions-only"])
        .stdin(Stdio::null())
        .output()
    else {
        return;
    };
    let advice = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && !advice.trim().is_empty() {
        println!("{}", ui::note(advice.trim()));
    }
}

/// A program built from the source is updated from the source. Replacing it
/// with a download would leave the source and the program out of step.
fn refuse_builds(program: &Path) -> Result<()> {
    match install_kind(program) {
        InstallKind::Release => Ok(()),
        InstallKind::Cargo => bail!(
            "this scaletta was built from the source with cargo ({}); update it the same way: \
             in your copy of the code, run `git pull && cargo install --locked --path crates/scaletta`",
            program.display()
        ),
        InstallKind::BuildFolder => bail!(
            "this scaletta runs from a build folder ({}); update the code with `git pull` and build it again",
            program.display()
        ),
    }
}

/// Asks before installing. Without a person at the keyboard there is nobody
/// to answer, so `--yes` has to say it instead.
fn confirmed(question: &str) -> Result<bool> {
    if !someone_is_watching() {
        bail!(
            "nobody is at the keyboard to confirm; run `scaletta update --yes` to install without asking"
        );
    }
    Confirm::with_theme(&ColorfulTheme::default())
        .with_prompt(question)
        .default(true)
        .interact()
        .map_err(|error| {
            let _ = Term::stderr().show_cursor();
            anyhow::anyhow!("the update was stopped: {error}")
        })
}

/// True when a person runs scaletta in a terminal. False for scheduled runs,
/// pipes and logs.
fn someone_is_watching() -> bool {
    io::stdin().is_terminal() && Term::stderr().is_term()
}

/// After a command, says on stderr when a newer version is out.
///
/// Only a person at a terminal sees it; scheduled runs and their logs never
/// do. GitHub is asked at most once a day, and every failure is silent: this
/// must never get in the way of the command itself. `[update] check = false`
/// in config.toml turns it off.
pub fn notice() {
    if !someone_is_watching() {
        return;
    }
    let Ok(paths) = Paths::locate() else {
        return;
    };
    let settings: Settings = load_section(&paths, "update")
        .ok()
        .flatten()
        .unwrap_or_default();
    if !settings.check {
        return;
    }

    let file = paths.file(notice::FILE);
    let mut last: Option<LastCheck> = std::fs::read(&file)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok());
    let now = unix_now();
    if notice::due(last.as_ref(), now) {
        let found = Releases::new(NOTICE_TIMEOUT)
            .latest()
            .ok()
            .map(|release| release.tag);
        let check = LastCheck {
            checked_at: now,
            // Offline, keep what the previous look found.
            latest: found.or_else(|| last.and_then(|last| last.latest)),
        };
        if let Ok(json) = serde_json::to_vec(&check) {
            let _ = write_atomic(&file, &json, false);
        }
        last = Some(check);
    }

    let current = current_version();
    if let Some(newer) = last.and_then(|last| notice::newer(&last, current)) {
        eprintln!();
        eprintln!(
            "{}",
            ui::note(&format!(
                "scaletta {newer} is out (you have {current}). Run {} to install it.",
                ui::link("scaletta update")
            ))
        );
    }
}
