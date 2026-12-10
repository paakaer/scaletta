use std::path::Path;

use anyhow::{Result, anyhow};
use clap::Subcommand;
use scaletta_core::{Notifier, Paths, unix_now, write_atomic};
use serde::{Deserialize, Serialize};

use crate::ui;

/// An alert with exactly the same text is not repeated for this long. A job
/// that runs every hour and keeps failing the same way would otherwise send
/// a message every hour, day and night.
const REPEAT_AFTER_SECS: u64 = 12 * 60 * 60;

/// The file that remembers the last alert, inside scaletta's folder.
const LAST_ALERT_FILE: &str = "last-alert.json";

/// The last alert that was sent.
#[derive(Debug, Serialize, Deserialize)]
struct LastAlert {
    message: String,
    sent_at: u64,
}

#[derive(Debug, Subcommand)]
pub enum NotifyCommand {
    /// Send a test message to every channel set up under [notify].
    Test,
}

pub fn run(command: NotifyCommand) -> Result<()> {
    match command {
        NotifyCommand::Test => {
            let notifier = notifier()?;
            ui::while_waiting("Sending a test message...", || {
                notifier.send(
                    "scaletta: test message",
                    "If you can read this, alerts from scaletta will reach you.",
                )
            })?;
            println!(
                "{}",
                ui::success(&format!(
                    "Sent a test message through {}.",
                    notifier.channels().join(" and ")
                ))
            );
        }
    }
    Ok(())
}

/// Tells the user that a command failed. Called by `main` when the command
/// was started with `--notify`.
pub fn alert(command_line: &str, error: &anyhow::Error) -> Result<()> {
    let notifier = notifier()?;
    // `{:#}` is the error followed by what caused it, on one line.
    let message = format!("scaletta {command_line}\n\n{error:#}");

    let memory = Paths::locate()?.file(LAST_ALERT_FILE);
    let now = unix_now();
    if !should_send(read_last_alert(&memory).as_ref(), &message, now) {
        eprintln!("The same alert was sent less than 12 hours ago, so it is not repeated yet.");
        return Ok(());
    }

    notifier.send("scaletta: a command failed", &message)?;

    // Failing to remember only means the next identical alert is sent too.
    let last = LastAlert {
        message,
        sent_at: now,
    };
    if let Ok(json) = serde_json::to_vec(&last) {
        let _ = write_atomic(&memory, &json, false);
    }
    Ok(())
}

/// Whether to send `message`, given the last alert that went out.
fn should_send(last: Option<&LastAlert>, message: &str, now: u64) -> bool {
    match last {
        Some(last) if last.message == message => {
            now.saturating_sub(last.sent_at) >= REPEAT_AFTER_SECS
        }
        _ => true,
    }
}

/// The last alert on record. A missing or unreadable file counts as none.
fn read_last_alert(path: &Path) -> Option<LastAlert> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// The notifier for the channels in `config.toml`, or an error that says
/// how to set one up.
fn notifier() -> Result<Notifier> {
    let paths = Paths::locate()?;
    Notifier::load(&paths)?.ok_or_else(|| {
        anyhow!(
            "no notification channel is set up: add a [notify] section to {} \
             (config.example.toml shows how)",
            paths.config_file().display()
        )
    })
}

/// The arguments this program was started with, minus `--notify`, as the
/// user would have typed them. Used to say which command failed.
pub fn command_line(arguments: impl Iterator<Item = String>) -> String {
    arguments
        .filter(|argument| argument != "--notify")
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60;

    fn last(message: &str, sent_at: u64) -> LastAlert {
        LastAlert {
            message: message.to_string(),
            sent_at,
        }
    }

    #[test]
    fn the_same_alert_is_not_repeated_within_twelve_hours() {
        let earlier = last("run failed", 100 * HOUR);

        assert!(!should_send(Some(&earlier), "run failed", 101 * HOUR));
        assert!(!should_send(Some(&earlier), "run failed", 112 * HOUR - 1));
        assert!(should_send(Some(&earlier), "run failed", 112 * HOUR));
    }

    #[test]
    fn a_different_alert_or_the_first_one_is_sent_at_once() {
        let earlier = last("run failed", 100 * HOUR);

        assert!(should_send(
            Some(&earlier),
            "something else failed",
            100 * HOUR + 1
        ));
        assert!(should_send(None, "run failed", 0));
    }

    #[test]
    fn an_unreadable_memory_file_counts_as_no_alert_yet() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LAST_ALERT_FILE);

        assert!(read_last_alert(&path).is_none());
        std::fs::write(&path, "{ nope").unwrap();
        assert!(read_last_alert(&path).is_none());
        std::fs::write(&path, r#"{"message":"m","sent_at":5}"#).unwrap();
        assert_eq!(read_last_alert(&path).unwrap().sent_at, 5);
    }

    #[test]
    fn command_line_leaves_out_the_notify_flag() {
        let arguments = ["--notify", "dailydrive", "run", "--podcasts-only"];
        assert_eq!(
            command_line(arguments.iter().map(|argument| argument.to_string())),
            "dailydrive run --podcasts-only"
        );
    }
}
