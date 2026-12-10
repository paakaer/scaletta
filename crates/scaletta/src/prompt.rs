//! Asking the user questions.
//!
//! The setup talks to a [`Prompter`] rather than to the terminal directly.
//! The real one reads the keyboard; the tests use one that answers from a
//! list, which lets the whole conversation be tested.

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Result, bail};

/// Something that can show text and collect answers.
pub trait Prompter {
    /// Shows a line of text.
    fn say(&mut self, text: &str);

    /// Asks a question and returns the answer, without surrounding spaces.
    /// An error means no more answers can be had.
    fn ask(&mut self, question: &str) -> Result<String>;

    /// Like `ask`, for a secret: the answer is not shown while it is typed.
    fn ask_secret(&mut self, question: &str) -> Result<String>;
}

/// Asks a question that has a suggested answer. Pressing Enter accepts it.
pub fn ask_or(prompter: &mut dyn Prompter, question: &str, suggestion: &str) -> Result<String> {
    let answer = prompter.ask(&format!("{question} [{suggestion}]"))?;
    Ok(if answer.is_empty() {
        suggestion.to_string()
    } else {
        answer
    })
}

/// Asks a yes-or-no question. Pressing Enter gives `default`.
pub fn confirm(prompter: &mut dyn Prompter, question: &str, default: bool) -> Result<bool> {
    let hint = if default { "Y/n" } else { "y/N" };
    loop {
        let answer = prompter.ask(&format!("{question} [{hint}]"))?;
        match answer.to_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => prompter.say("Please answer y or n."),
        }
    }
}

/// Shows numbered options and returns the position of the one chosen,
/// counting from zero. Pressing Enter gives `default`.
pub fn choose(
    prompter: &mut dyn Prompter,
    question: &str,
    options: &[&str],
    default: usize,
) -> Result<usize> {
    prompter.say(question);
    for (index, option) in options.iter().enumerate() {
        prompter.say(&format!("  {}. {option}", index + 1));
    }
    loop {
        let answer = prompter.ask(&format!("Choose 1 to {} [{}]", options.len(), default + 1))?;
        if answer.is_empty() {
            return Ok(default);
        }
        match answer.parse::<usize>() {
            Ok(number) if (1..=options.len()).contains(&number) => return Ok(number - 1),
            _ => prompter.say(&format!(
                "Please type a number from 1 to {}.",
                options.len()
            )),
        }
    }
}

/// Shows numbered options and returns the positions of the ones chosen,
/// counting from zero, in the order they were typed. Pressing Enter chooses
/// none, and `all` chooses every one.
pub fn choose_many(
    prompter: &mut dyn Prompter,
    question: &str,
    options: &[&str],
) -> Result<Vec<usize>> {
    prompter.say(question);
    for (index, option) in options.iter().enumerate() {
        prompter.say(&format!("  {}. {option}", index + 1));
    }
    ask_until(
        prompter,
        "Their numbers, separated by spaces or commas (\"all\" for all, Enter for none)",
        |text| parse_choices(text, options.len()),
    )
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
            Err(problem) => prompter.say(&problem),
        }
    }
}

/// The real prompter: prints to the screen and reads the keyboard.
pub struct Terminal {
    /// Whether a person is typing. When the input comes from a file or
    /// another program instead, secrets are read from it like any answer.
    interactive: bool,
}

impl Terminal {
    pub fn new() -> Self {
        Terminal {
            interactive: io::stdin().is_terminal(),
        }
    }
}

impl Prompter for Terminal {
    fn say(&mut self, text: &str) {
        println!("{text}");
    }

    fn ask(&mut self, question: &str) -> Result<String> {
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

    fn ask_secret(&mut self, question: &str) -> Result<String> {
        if !self.interactive {
            return self.ask(question);
        }
        let secret = rpassword::prompt_password(format!("{question} (not shown as you type): "))?;
        Ok(secret.trim().to_string())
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
    fn enter_accepts_the_suggestion() {
        let mut prompter = Scripted::new(&["", "other"]);
        assert_eq!(
            ask_or(&mut prompter, "Name", "Daily Drive").unwrap(),
            "Daily Drive"
        );
        assert_eq!(
            ask_or(&mut prompter, "Name", "Daily Drive").unwrap(),
            "other"
        );
        assert_eq!(prompter.transcript[0], "? Name [Daily Drive]");
    }

    #[test]
    fn confirm_understands_yes_no_and_enter() {
        let mut prompter = Scripted::new(&["", "", "y", "NO", "maybe", "yes"]);
        assert!(confirm(&mut prompter, "Go on?", true).unwrap());
        assert!(!confirm(&mut prompter, "Go on?", false).unwrap());
        assert!(confirm(&mut prompter, "Go on?", false).unwrap());
        assert!(!confirm(&mut prompter, "Go on?", true).unwrap());
        // "maybe" is asked again.
        assert!(confirm(&mut prompter, "Go on?", false).unwrap());
        assert!(prompter.shown().contains("Please answer y or n."));
        assert!(prompter.shown().contains("? Go on? [Y/n]"));
        assert!(prompter.shown().contains("? Go on? [y/N]"));
    }

    #[test]
    fn choose_returns_the_position_and_rejects_nonsense() {
        let options = ["first", "second", "third"];
        let mut prompter = Scripted::new(&["2", "", "0", "four", "3"]);
        assert_eq!(choose(&mut prompter, "Which?", &options, 0).unwrap(), 1);
        assert_eq!(choose(&mut prompter, "Which?", &options, 2).unwrap(), 2);
        // 0 and "four" are refused, then 3 is taken.
        assert_eq!(choose(&mut prompter, "Which?", &options, 0).unwrap(), 2);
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
        assert_eq!(
            choose_many(&mut prompter, "Which?", &options).unwrap(),
            [2, 0]
        );
        // A number typed twice counts once.
        assert_eq!(
            choose_many(&mut prompter, "Which?", &options).unwrap(),
            [1, 2]
        );
        // Enter chooses nothing.
        assert!(
            choose_many(&mut prompter, "Which?", &options)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            choose_many(&mut prompter, "Which?", &options).unwrap(),
            [0, 1, 2]
        );
        assert!(prompter.shown().contains("  3. third"));
    }

    #[test]
    fn choose_many_asks_again_when_one_of_the_numbers_is_wrong() {
        let options = ["first", "second", "third"];
        let mut prompter = Scripted::new(&["1, 4", "0", "1 two", "1-2", "2"]);
        assert_eq!(choose_many(&mut prompter, "Which?", &options).unwrap(), [1]);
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
        assert!(confirm(&mut prompter, "Go on?", true).is_err());
    }
}
