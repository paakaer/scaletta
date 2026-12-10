//! The `scaletta` command-line program.
//!
//! This crate only reads the command line and prints results. The actual
//! work lives in the library crates, where it can be tested without a
//! terminal. Each group of subcommands has its own file.

mod auth_cmd;
mod capsule_cmd;
mod dailydrive_cmd;
mod history_cmd;
mod notify_cmd;
mod prompt;
mod rediscover_cmd;
mod session;
mod setup_cmd;
mod spotify_cmd;
mod ui;
mod update_cmd;

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// A companion toolkit for Spotify.
#[derive(Debug, Parser)]
#[command(name = "scaletta", version, about)]
struct Cli {
    /// If the command fails, send a notification. Meant for scheduled runs,
    /// where nobody is watching. Needs a [notify] section in config.toml.
    #[arg(long, global = true)]
    notify: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Log in to Spotify, or check and remove the saved login.
    #[command(subcommand)]
    Auth(auth_cmd::AuthCommand),

    /// Each month's most played tracks, saved to a playlist of their own.
    #[command(subcommand)]
    Capsule(capsule_cmd::CapsuleCommand),

    /// A playlist that mixes podcast episodes with music.
    #[command(subcommand)]
    Dailydrive(dailydrive_cmd::DailydriveCommand),

    /// Keep a record of everything you play, and see statistics from it.
    #[command(subcommand)]
    History(history_cmd::HistoryCommand),

    /// Check that notifications reach you.
    #[command(subcommand)]
    Notify(notify_cmd::NotifyCommand),

    /// A playlist of all-time favourites you have stopped playing.
    #[command(subcommand)]
    Rediscover(rediscover_cmd::RediscoverCommand),

    /// Set scaletta up step by step: it asks, and writes config.toml.
    Setup,

    /// Look things up on Spotify. Handy for checking IDs and the login.
    #[command(subcommand)]
    Spotify(spotify_cmd::SpotifyCommand),

    /// Install the newest release of scaletta, or check whether there is one.
    Update(update_cmd::UpdateArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // `scaletta update` says everything about new versions itself.
    let notice = !matches!(cli.command, Command::Update(_));
    let code = match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report(&error, cli.notify);
            ExitCode::FAILURE
        }
    };
    // Last, so it never pushes the command's own output out of sight.
    if notice {
        update_cmd::notice();
    }
    code
}

/// Prints a failed command's error, and sends an alert about it when the
/// command was started with `--notify`.
fn report(error: &anyhow::Error, notify: bool) {
    // `{:#}` prints the error followed by what caused it, on one line. An
    // expected failure such as "not logged in" should read as a sentence,
    // not as a crash with a stack trace.
    eprintln!("{}", ui::error(&format!("{error:#}")));
    if notify {
        // Skip the program's own name, which is the first argument.
        let command_line = notify_cmd::command_line(std::env::args().skip(1));
        if let Err(problem) = notify_cmd::alert(&command_line, error) {
            eprintln!("And the notification about it could not be sent: {problem:#}");
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Auth(command) => auth_cmd::run(command),
        Command::Capsule(command) => capsule_cmd::run(command),
        Command::Dailydrive(command) => dailydrive_cmd::run(command),
        Command::History(command) => history_cmd::run(command),
        Command::Notify(command) => notify_cmd::run(command),
        Command::Rediscover(command) => rediscover_cmd::run(command),
        Command::Setup => setup_cmd::run(),
        Command::Spotify(command) => spotify_cmd::run(command),
        Command::Update(args) => update_cmd::run(args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// Parses a command line the way `main` would, without the program name.
    pub(crate) fn parse(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(["scaletta"].iter().chain(arguments))
    }

    #[test]
    fn command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_group_is_reachable() {
        assert!(matches!(
            parse(&["auth", "status"]).unwrap().command,
            Command::Auth(_)
        ));
        assert!(matches!(
            parse(&["dailydrive", "preview"]).unwrap().command,
            Command::Dailydrive(_)
        ));
        assert!(matches!(
            parse(&["spotify", "search", "x"]).unwrap().command,
            Command::Spotify(_)
        ));
        assert!(matches!(
            parse(&["notify", "test"]).unwrap().command,
            Command::Notify(_)
        ));
        assert!(matches!(
            parse(&["history", "sync"]).unwrap().command,
            Command::History(_)
        ));
        assert!(matches!(
            parse(&["rediscover", "run"]).unwrap().command,
            Command::Rediscover(_)
        ));
        assert!(matches!(
            parse(&["capsule", "run"]).unwrap().command,
            Command::Capsule(_)
        ));
        assert!(matches!(parse(&["setup"]).unwrap().command, Command::Setup));
        assert!(matches!(
            parse(&["update", "--check"]).unwrap().command,
            Command::Update(_)
        ));
    }

    #[test]
    fn notify_flag_works_before_or_after_the_command() {
        assert!(!parse(&["auth", "status"]).unwrap().notify);
        assert!(parse(&["--notify", "auth", "status"]).unwrap().notify);
        assert!(parse(&["dailydrive", "run", "--notify"]).unwrap().notify);
    }
}
