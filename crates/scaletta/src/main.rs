//! The `scaletta` command-line program.
//!
//! This crate only reads the command line and prints results. The actual
//! work lives in the library crates, where it can be tested without a
//! terminal. Each group of subcommands has its own file.

mod auth_cmd;
mod dailydrive_cmd;
mod session;
mod spotify_cmd;

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// A companion toolkit for Spotify.
#[derive(Debug, Parser)]
#[command(name = "scaletta", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Log in to Spotify, or check and remove the saved login.
    #[command(subcommand)]
    Auth(auth_cmd::AuthCommand),

    /// A playlist that mixes podcast episodes with music.
    #[command(subcommand)]
    Dailydrive(dailydrive_cmd::DailydriveCommand),

    /// Look things up on Spotify. Handy for checking IDs and the login.
    #[command(subcommand)]
    Spotify(spotify_cmd::SpotifyCommand),
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // `{:#}` prints the error followed by what caused it, on one
            // line. An expected failure such as "not logged in" should read
            // as a sentence, not as a crash with a stack trace.
            eprintln!("Error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Auth(command) => auth_cmd::run(command),
        Command::Dailydrive(command) => dailydrive_cmd::run(command),
        Command::Spotify(command) => spotify_cmd::run(command),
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
    }
}
