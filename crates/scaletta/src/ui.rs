//! How scaletta looks in the terminal: colours, symbols and spinners.
//!
//! Every command prints through these helpers, so the look is decided in
//! one place. They are built on the `console` and `indicatif` crates, which
//! notice when the output is not a terminal (a file, a pipe, a scheduled
//! run's log) and then print plain text without colour codes or spinners.

use std::fmt::Display;
use std::time::Duration;

use console::{Emoji, StyledObject, style};
use indicatif::{ProgressBar, ProgressStyle};

/// `Emoji` shows the first text where the terminal can draw it and the
/// second one elsewhere, such as in the old Windows console.
const TICK: Emoji = Emoji("✔ ", "OK ");
const WARNING: Emoji = Emoji("⚠ ", "! ");

/// The title of a step or section, such as "Step 1 of 4: your Spotify app".
pub fn heading(text: &str) -> String {
    paint(style(text).bold().cyan())
}

/// Something that went well.
pub fn success(text: &str) -> String {
    format!("{}{text}", paint(style(TICK).green().bold()))
}

/// Something the user should know about, but that did not stop the command.
pub fn warning(text: &str) -> String {
    format!(
        "{}{}",
        paint(style(WARNING).yellow().bold()),
        paint(style(text).yellow())
    )
}

/// "Note: ..." with the label picked out.
pub fn note(text: &str) -> String {
    format!("{} {text}", paint(style("Note:").yellow().bold()))
}

/// "Dry run: ..." with the label picked out.
pub fn dry_run(text: &str) -> String {
    format!("{} {text}", paint(style("Dry run:").magenta().bold()))
}

/// The "Error:" line `main` prints when a command fails. Goes to stderr, so
/// colour is decided by whether stderr is a terminal.
pub fn error(text: &str) -> String {
    format!(
        "{} {text}",
        paint(style("Error:").for_stderr().red().bold())
    )
}

/// Text of less importance: URIs, counts, hints.
pub fn dim(text: impl Display) -> String {
    paint(style(text).dim())
}

/// A web address or a command to type, picked out so it is easy to find.
pub fn link(text: impl Display) -> String {
    paint(style(text).cyan().underlined())
}

/// A coloured label of fixed width, used in listings.
pub fn label(text: &str, width: usize, colour: console::Color) -> String {
    paint(style(format!("{text:<width$}")).fg(colour))
}

/// Starts a spinner with `message` on stderr. It turns until the returned
/// bar is dropped or `finish_and_clear` is called on it, and leaves no
/// trace on the screen afterwards. Where stderr is not a terminal nothing
/// is drawn at all.
pub fn spinner(message: impl Into<String>) -> ProgressBar {
    let bar = ProgressBar::new_spinner();
    bar.set_style(
        ProgressStyle::with_template("{spinner:.cyan} {msg}")
            .expect("the spinner template is fixed and valid")
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ "),
    );
    bar.set_message(message.into());
    bar.enable_steady_tick(Duration::from_millis(80));
    bar
}

/// Runs `work` with a spinner showing `message`, and clears the spinner
/// when it is done, whether it worked or not.
pub fn while_waiting<T>(message: &str, work: impl FnOnce() -> T) -> T {
    let bar = spinner(message.to_string());
    let result = work();
    bar.finish_and_clear();
    result
}

/// Turns styled text into a `String`. Tests compare output with plain text,
/// and whether `console` adds colour depends on how the tests are run, so in
/// tests the style is left out altogether.
fn paint<D: Display>(styled: StyledObject<D>) -> String {
    if cfg!(test) {
        // `force_styling(false)` makes `Display` print the text alone.
        styled.force_styling(false).to_string()
    } else {
        styled.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_see_plain_text() {
        assert_eq!(heading("Step 1"), "Step 1");
        assert_eq!(note("look"), "Note: look");
        assert_eq!(dry_run("nothing changed"), "Dry run: nothing changed");
        assert_eq!(dim(3), "3");
        assert_eq!(label("music", 8, console::Color::Green), "music   ");
    }
}
