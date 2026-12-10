//! Asking the user questions.
//!
//! The setup talks to a [`Prompter`] rather than to the terminal directly.
//! The real one ([`Terminal`]) draws menus and yes/no questions with the
//! `dialoguer` crate; the tests use one that answers from a list, which lets
//! the whole conversation be tested.
//!
//! The trait's provided methods (the ones with a body) do everything with
//! plain lines of text, on top of `say` and `ask`. That is what the tests
//! and a non-interactive terminal get. `Terminal` overrides them when a
//! person is typing. In C++ terms: virtual functions with a default
//! implementation in the base class.

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Result, bail};
use console::{Term, measure_text_width, truncate_str};
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Confirm, Input, MultiSelect, Password, Select};
use indicatif::ProgressBar;

use crate::ui;

/// Something that can show text and collect answers.
pub trait Prompter {
    /// Shows a line of text.
    fn say(&mut self, text: &str);

    /// Asks a question and returns the answer, without surrounding spaces.
    /// An error means no more answers can be had.
    fn ask(&mut self, question: &str) -> Result<String>;

    /// Like `ask`, for a secret: the answer is not shown while it is typed.
    fn ask_secret(&mut self, question: &str) -> Result<String>;

    /// Shows the title of a step.
    fn heading(&mut self, text: &str) {
        self.say(text);
    }

    /// Shows that something worked.
    fn success(&mut self, text: &str) {
        self.say(text);
    }

    /// Shows that something did not work, or needs the user's attention.
    fn warn(&mut self, text: &str) {
        self.say(text);
    }

    /// Says that something slow has started, such as a call to Spotify. The
    /// terminal shows a spinner until the next thing is shown or asked.
    fn busy(&mut self, text: &str) {
        self.say(text);
    }

    /// Asks a question that has a suggested answer. Pressing Enter accepts it.
    fn ask_or(&mut self, question: &str, suggestion: &str) -> Result<String> {
        let answer = self.ask(&format!("{question} [{suggestion}]"))?;
        Ok(if answer.is_empty() {
            suggestion.to_string()
        } else {
            answer
        })
    }

    /// Asks a yes-or-no question. Pressing Enter gives `default`.
    fn confirm(&mut self, question: &str, default: bool) -> Result<bool> {
        let hint = if default { "Y/n" } else { "y/N" };
        loop {
            let answer = self.ask(&format!("{question} [{hint}]"))?;
            match answer.to_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => self.say("Please answer y or n."),
            }
        }
    }

    /// Offers a list of options and returns the position of the one chosen,
    /// counting from zero. Pressing Enter gives `default`.
    fn choose(&mut self, question: &str, options: &[&str], default: usize) -> Result<usize> {
        self.say(question);
        for (index, option) in options.iter().enumerate() {
            self.say(&format!("  {}. {option}", index + 1));
        }
        loop {
            let answer = self.ask(&format!("Choose 1 to {} [{}]", options.len(), default + 1))?;
            if answer.is_empty() {
                return Ok(default);
            }
            match answer.parse::<usize>() {
                Ok(number) if (1..=options.len()).contains(&number) => return Ok(number - 1),
                _ => self.say(&format!(
                    "Please type a number from 1 to {}.",
                    options.len()
                )),
            }
        }
    }

    /// Offers a list of options and returns the positions of the ones
    /// chosen, counting from zero. Choosing none is allowed. Typed as text,
    /// the positions come in the order typed, and `all` chooses every one.
    fn choose_many(&mut self, question: &str, options: &[&str]) -> Result<Vec<usize>> {
        self.say(question);
        for (index, option) in options.iter().enumerate() {
            self.say(&format!("  {}. {option}", index + 1));
        }
        loop {
            let answer = self.ask(
                "Their numbers, separated by spaces or commas (\"all\" for all, Enter for none)",
            )?;
            match parse_choices(&answer, options.len()) {
                Ok(chosen) => return Ok(chosen),
                Err(problem) => self.warn(&problem),
            }
        }
    }
}

/// Reads an answer such as `2, 5 1` or `all` into positions counted from
/// zero. A number typed twice counts once.
fn parse_choices(text: &str, count: usize) -> Result<Vec<usize>, String> {
    if text.eq_ignore_ascii_case("all") {
        return Ok((0..count).collect());
    }

    let mut chosen = Vec::new();
    let words = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|word| !word.is_empty());
    for word in words {
        match word.parse::<usize>() {
            Ok(number) if (1..=count).contains(&number) => {
                if !chosen.contains(&(number - 1)) {
                    chosen.push(number - 1);
                }
            }
            _ => return Err(format!("{word:?} is not a number from 1 to {count}.")),
        }
    }
    Ok(chosen)
}

/// Asks until `read` accepts the answer. `read` turns the text into a value
/// or explains what is wrong with it, and the explanation is shown.
pub fn ask_until<T>(
    prompter: &mut dyn Prompter,
    question: &str,
    read: impl Fn(&str) -> Result<T, String>,
) -> Result<T> {
    loop {
        let answer = prompter.ask(question)?;
        match read(&answer) {
            Ok(value) => return Ok(value),
            Err(problem) => prompter.warn(&problem),
        }
    }
}

/// Like [`ask_until`], with a suggested answer that Enter accepts. The
/// suggestion goes through `read` like a typed answer.
pub fn ask_until_or<T>(
    prompter: &mut dyn Prompter,
    question: &str,
    suggestion: &str,
    read: impl Fn(&str) -> Result<T, String>,
) -> Result<T> {
    loop {
        let answer = prompter.ask_or(question, suggestion)?;
        match read(&answer) {
            Ok(value) => return Ok(value),
            Err(problem) => prompter.warn(&problem),
        }
    }
}

/// The real prompter: prints to the screen and reads the keyboard.
///
/// When a person is typing, questions are drawn by `dialoguer`: options are
/// picked with the arrow keys and yes/no takes a single key. When the input
/// comes from a file or another program instead, every question is a plain
/// line, so scripted answers keep working.
pub struct Terminal {
    interactive: bool,
    theme: ColorfulTheme,
    /// The spinner started by `busy`, if it is still turning.
    spinner: Option<ProgressBar>,
}

impl Terminal {
    pub fn new() -> Self {
        Terminal {
            // `dialoguer` draws on stderr and reads the keyboard, so both
            // have to be a terminal.
            interactive: io::stdin().is_terminal() && Term::stderr().is_term(),
            theme: ColorfulTheme::default(),
            spinner: None,
        }
    }

    /// Clears the spinner before anything else is shown.
    fn stop_spinner(&mut self) {
        if let Some(spinner) = self.spinner.take() {
            spinner.finish_and_clear();
        }
    }

    /// The width of the terminal `dialoguer` draws on, in columns.
    fn columns(&self) -> usize {
        usize::from(Term::stderr().size().1)
    }

    /// Returns what to give `dialoguer` as the question. A question that
    /// would wrap is printed as a line of its own first, and `dialoguer`
    /// gets `short` instead (see [`fits_on_one_line`]). `hint` is added
    /// after either, as in "Which ones? (Space to tick)".
    fn one_line(&mut self, question: &str, hint: &str, short: &str) -> String {
        let with_hint = |text: &str| {
            if hint.is_empty() {
                text.to_string()
            } else {
                format!("{text} {hint}")
            }
        };
        let columns = self.columns();
        let full = with_hint(question);
        if fits_on_one_line(&full, columns) {
            return full;
        }
        println!("{question}");
        let short = with_hint(short);
        if fits_on_one_line(&short, columns) {
            short
        } else {
            // A very narrow terminal: the hint goes, then the label is cut.
            let room = columns.saturating_sub(PROMPT_ROOM).max(5);
            truncate_str(&short, room, "…").into_owned()
        }
    }

    /// How many lines a menu may take, its question included. `dialoguer`
    /// would fill the whole screen, which scrolls away the lines just above
    /// the menu, such as the question printed by `one_line`. This leaves
    /// room for a heading and two lines of explanation.
    fn menu_height(&self) -> usize {
        usize::from(Term::stderr().size().0).saturating_sub(4)
    }

    /// The options of a menu, each cut to fit on one line.
    fn fit_options(&self, options: &[&str]) -> Vec<String> {
        let columns = self.columns();
        options
            .iter()
            .map(|option| fit_option(option, columns))
            .collect()
    }

    /// Reads a line the plain way.
    fn read_line(&mut self, question: &str) -> Result<String> {
        print!("{question}: ");
        io::stdout().flush()?;

        let mut line = String::new();
        // Reading nothing at all means the input has ended (Ctrl-D, or the
        // end of a file), as opposed to an empty line.
        if io::stdin().lock().read_line(&mut line)? == 0 {
            bail!("the input ended before setup was finished");
        }
        if !self.interactive {
            // Nobody typed the answer, so there is no line break on screen.
            println!();
        }
        Ok(line.trim().to_string())
    }
}

/// Columns that `dialoguer` adds to a question on the same line: the `? `
/// in front, the `›` after it, and a hint such as `[y/N]` or
/// `[Page 12/12]`. Generous on purpose: a line too many is harmless, a column
/// too few brings back the bug described at [`fits_on_one_line`].
const PROMPT_ROOM: usize = 16;

/// Columns in front of each option of a menu: the arrow that marks the
/// current one and the tick box.
const ITEM_ROOM: usize = 6;

/// Whether a question can be drawn by `dialoguer` without wrapping.
///
/// `dialoguer` redraws a menu after every key press. To do so it moves the
/// cursor up by the number of lines it drew and clears them, and it counts a
/// question as one line however long it is. A question wider than the
/// terminal wraps onto a second line that is never cleared, so every key
/// press leaves one more copy of the question on screen. The same goes for
/// an option of a menu that is wider than the terminal.
///
/// `columns` of 0 means the width is not known (not a terminal), where
/// nothing wraps.
fn fits_on_one_line(question: &str, columns: usize) -> bool {
    columns == 0 || measure_text_width(question) + PROMPT_ROOM <= columns
}

/// Cuts an option of a menu to the width of the terminal, ending it with
/// `…` when something was cut. See [`fits_on_one_line`] for why.
fn fit_option(option: &str, columns: usize) -> String {
    if columns == 0 {
        return option.to_string();
    }
    let room = columns.saturating_sub(ITEM_ROOM).max(10);
    truncate_str(option, room, "…").into_owned()
}

/// Turns a `dialoguer` failure into ours. Ctrl-C in a menu can leave the
/// cursor hidden, so it is shown again first.
fn interrupted(error: dialoguer::Error) -> anyhow::Error {
    let _ = Term::stderr().show_cursor();
    anyhow::anyhow!("setup was stopped: {error}")
}

impl Prompter for Terminal {
    fn say(&mut self, text: &str) {
        self.stop_spinner();
        println!("{text}");
    }

    fn heading(&mut self, text: &str) {
        self.say(&ui::heading(text));
    }

    fn success(&mut self, text: &str) {
        self.say(&ui::success(text));
    }

    fn warn(&mut self, text: &str) {
        self.say(&ui::warning(text));
    }

    fn busy(&mut self, text: &str) {
        self.stop_spinner();
        if self.interactive {
            self.spinner = Some(ui::spinner(text));
        } else {
            println!("{text}");
        }
    }

    fn ask(&mut self, question: &str) -> Result<String> {
        self.stop_spinner();
        if !self.interactive {
            return self.read_line(question);
        }
        let prompt = self.one_line(question, "", "Answer");
        let answer: String = Input::with_theme(&self.theme)
            .with_prompt(prompt)
            .allow_empty(true)
            .interact_text()
            .map_err(interrupted)?;
        Ok(answer.trim().to_string())
    }

    fn ask_secret(&mut self, question: &str) -> Result<String> {
        self.stop_spinner();
        if !self.interactive {
            return self.read_line(question);
        }
        let prompt = self.one_line(question, "(hidden as you type)", "Answer");
        let secret = Password::with_theme(&self.theme)
            .with_prompt(prompt)
            .allow_empty_password(true)
            .interact()
            .map_err(interrupted)?;
        Ok(secret.trim().to_string())
    }

    fn ask_or(&mut self, question: &str, suggestion: &str) -> Result<String> {
        self.stop_spinner();
        if !self.interactive {
            let answer = self.read_line(&format!("{question} [{suggestion}]"))?;
            return Ok(if answer.is_empty() {
                suggestion.to_string()
            } else {
                answer
            });
        }
        // The suggestion is shown after the question, so it counts too.
        let prompt = self.one_line(question, "", "Answer");
        let prompt = if fits_on_one_line(&format!("{prompt} ({suggestion})"), self.columns()) {
            prompt
        } else {
            println!("Suggested: {suggestion}");
            "Answer".to_string()
        };
        let answer: String = Input::with_theme(&self.theme)
            .with_prompt(prompt)
            .default(suggestion.to_string())
            .interact_text()
            .map_err(interrupted)?;
        Ok(answer.trim().to_string())
    }

    fn confirm(&mut self, question: &str, default: bool) -> Result<bool> {
        self.stop_spinner();
        if !self.interactive {
            return plain(self).confirm(question, default);
        }
        let prompt = self.one_line(question, "", "Yes or no");
        Confirm::with_theme(&self.theme)
            .with_prompt(prompt)
            .default(default)
            .interact()
            .map_err(interrupted)
    }

    fn choose(&mut self, question: &str, options: &[&str], default: usize) -> Result<usize> {
        self.stop_spinner();
        if !self.interactive {
            return plain(self).choose(question, options, default);
        }
        let prompt = self.one_line(question, "", "Your choice");
        let options = self.fit_options(options);
        Select::with_theme(&self.theme)
            .with_prompt(prompt)
            .items(&options)
            .max_length(self.menu_height())
            .default(default)
            .interact()
            .map_err(interrupted)
    }

    fn choose_many(&mut self, question: &str, options: &[&str]) -> Result<Vec<usize>> {
        self.stop_spinner();
        if !self.interactive {
            return plain(self).choose_many(question, options);
        }
        // Positions come back in list order, not in the order ticked.
        let prompt = self.one_line(question, "(Space to tick, Enter when done)", "Your picks");
        let options = self.fit_options(options);
        MultiSelect::with_theme(&self.theme)
            .with_prompt(prompt)
            .items(&options)
            .max_length(self.menu_height())
            .interact()
            .map_err(interrupted)
    }
}

/// The terminal seen through the trait's plain-text methods, for when no
/// person is typing. `Plain` overrides nothing, so `confirm` and `choose`
/// on it run the provided versions, which call back into `say` and `ask`.
fn plain(terminal: &mut Terminal) -> Plain<'_> {
    Plain(terminal)
}

struct Plain<'a>(&'a mut Terminal);

impl Prompter for Plain<'_> {
    fn say(&mut self, text: &str) {
        self.0.say(text);
    }

    fn ask(&mut self, question: &str) -> Result<String> {
        self.0.read_line(question)
    }

    fn ask_secret(&mut self, question: &str) -> Result<String> {
        self.0.read_line(question)
    }
}

/// A prompter that answers from a prepared list and keeps everything it was
/// told to show. For tests.
#[cfg(test)]
pub struct Scripted {
    answers: std::collections::VecDeque<String>,
    pub transcript: Vec<String>,
}

#[cfg(test)]
impl Scripted {
    pub fn new(answers: &[&str]) -> Self {
        Scripted {
            answers: answers.iter().map(|answer| answer.to_string()).collect(),
            transcript: Vec::new(),
        }
    }

    /// Everything shown and asked so far, one item per line.
    pub fn shown(&self) -> String {
        self.transcript.join("\n")
    }

    /// How many prepared answers were not needed.
    pub fn unused(&self) -> usize {
        self.answers.len()
    }
}

#[cfg(test)]
impl Prompter for Scripted {
    fn say(&mut self, text: &str) {
        self.transcript.push(text.to_string());
    }

    fn ask(&mut self, question: &str) -> Result<String> {
        self.transcript.push(format!("? {question}"));
        match self.answers.pop_front() {
            Some(answer) => Ok(answer),
            None => bail!("the test ran out of answers at: {question}"),
        }
    }

    fn ask_secret(&mut self, question: &str) -> Result<String> {
        self.ask(&format!("(secret) {question}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_wider_than_the_terminal_does_not_fit() {
        // The question from the bug report, with its hint, in a terminal
        // 120 columns wide: it wrapped, and every key press left a copy.
        let question = "Now your podcasts. These are the ones you follow on Spotify. \
                        Which should go in? (Space to tick, Enter when done)";
        assert!(!fits_on_one_line(question, 120));
        assert!(fits_on_one_line(
            "Which should go in? (Space to tick, Enter when done)",
            80
        ));
    }

    #[test]
    fn the_room_for_dialoguer_is_counted() {
        let question = "x".repeat(70);
        assert!(fits_on_one_line(&question, 70 + PROMPT_ROOM));
        assert!(!fits_on_one_line(&question, 70 + PROMPT_ROOM - 1));
    }

    #[test]
    fn an_unknown_width_never_wraps() {
        assert!(fits_on_one_line(&"x".repeat(500), 0));
        assert_eq!(fit_option(&"x".repeat(500), 0).len(), 500);
    }

    #[test]
    fn long_options_are_cut_to_the_terminal() {
        let name = "Nova Lectio - Storie di Geopolitica, Economia e Strategia per capire il mondo";
        let cut = fit_option(name, 40);
        assert_eq!(measure_text_width(&cut), 40 - ITEM_ROOM);
        assert!(cut.ends_with('…'));
        assert_eq!(fit_option("Grano", 40), "Grano");
    }

    #[test]
    fn options_are_measured_by_columns_not_bytes() {
        // Accented letters take two bytes but one column.
        let name = "è".repeat(30);
        assert_eq!(fit_option(&name, 40), name);
    }

    #[test]
    fn enter_accepts_the_suggestion() {
        let mut prompter = Scripted::new(&["", "other"]);
        assert_eq!(
            prompter.ask_or("Name", "Daily Drive").unwrap(),
            "Daily Drive"
        );
        assert_eq!(prompter.ask_or("Name", "Daily Drive").unwrap(), "other");
        assert_eq!(prompter.transcript[0], "? Name [Daily Drive]");
    }

    #[test]
    fn confirm_understands_yes_no_and_enter() {
        let mut prompter = Scripted::new(&["", "", "y", "NO", "maybe", "yes"]);
        assert!(prompter.confirm("Go on?", true).unwrap());
        assert!(!prompter.confirm("Go on?", false).unwrap());
        assert!(prompter.confirm("Go on?", false).unwrap());
        assert!(!prompter.confirm("Go on?", true).unwrap());
        // "maybe" is asked again.
        assert!(prompter.confirm("Go on?", false).unwrap());
        assert!(prompter.shown().contains("Please answer y or n."));
        assert!(prompter.shown().contains("? Go on? [Y/n]"));
        assert!(prompter.shown().contains("? Go on? [y/N]"));
    }

    #[test]
    fn choose_returns_the_position_and_rejects_nonsense() {
        let options = ["first", "second", "third"];
        let mut prompter = Scripted::new(&["2", "", "0", "four", "3"]);
        assert_eq!(prompter.choose("Which?", &options, 0).unwrap(), 1);
        assert_eq!(prompter.choose("Which?", &options, 2).unwrap(), 2);
        // 0 and "four" are refused, then 3 is taken.
        assert_eq!(prompter.choose("Which?", &options, 0).unwrap(), 2);
        assert!(prompter.shown().contains("  2. second"));
        assert!(
            prompter
                .shown()
                .contains("Please type a number from 1 to 3.")
        );
    }

    #[test]
    fn choose_many_takes_several_numbers_in_the_order_typed() {
        let options = ["first", "second", "third"];
        let mut prompter = Scripted::new(&["3, 1", "2 2,3", "", "ALL"]);
        assert_eq!(prompter.choose_many("Which?", &options).unwrap(), [2, 0]);
        // A number typed twice counts once.
        assert_eq!(prompter.choose_many("Which?", &options).unwrap(), [1, 2]);
        // Enter chooses nothing.
        assert!(prompter.choose_many("Which?", &options).unwrap().is_empty());
        assert_eq!(prompter.choose_many("Which?", &options).unwrap(), [0, 1, 2]);
        assert!(prompter.shown().contains("  3. third"));
    }

    #[test]
    fn choose_many_asks_again_when_one_of_the_numbers_is_wrong() {
        let options = ["first", "second", "third"];
        let mut prompter = Scripted::new(&["1, 4", "0", "1 two", "1-2", "2"]);
        assert_eq!(prompter.choose_many("Which?", &options).unwrap(), [1]);
        let shown = prompter.shown();
        assert!(shown.contains("\"4\" is not a number from 1 to 3."));
        assert!(shown.contains("\"0\" is not a number from 1 to 3."));
        assert!(shown.contains("\"two\" is not a number from 1 to 3."));
        assert!(shown.contains("\"1-2\" is not a number from 1 to 3."));
    }

    #[test]
    fn ask_until_repeats_the_question_with_the_reason() {
        let mut prompter = Scripted::new(&["abc", "7"]);
        let number = ask_until(&mut prompter, "How many", |text| {
            text.parse::<u32>()
                .map_err(|_| format!("{text:?} is not a number."))
        })
        .unwrap();
        assert_eq!(number, 7);
        assert!(prompter.shown().contains("\"abc\" is not a number."));
    }

    #[test]
    fn running_out_of_input_is_an_error_not_an_endless_loop() {
        let mut prompter = Scripted::new(&["maybe"]);
        assert!(prompter.confirm("Go on?", true).is_err());
    }
}
