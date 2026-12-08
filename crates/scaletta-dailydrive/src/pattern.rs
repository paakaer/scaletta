use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// What kind of item one position of a [`MixPattern`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Podcast,
    Music,
}

/// The repeating order of podcast and music slots, written with one letter
/// per slot: `P` for a podcast episode and `M` for a song. `PMMMM` means one
/// episode, four songs, then start over.
///
/// A pattern can only be created by parsing (or `Default`), so every
/// `MixPattern` that exists is known to be valid and non-empty. That holds
/// for settings files too: serde reads the text and passes it through the
/// same parser.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct MixPattern(Vec<Slot>);

/// Why a string could not be read as a [`MixPattern`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    #[error("mix pattern is empty; use the letters P and M, for example PMMMM")]
    Empty,
    #[error("mix pattern has {found:?} at position {position}; only P and M are allowed")]
    InvalidChar { found: char, position: usize },
}

impl MixPattern {
    /// The slots of one pass through the pattern, in order.
    pub fn slots(&self) -> &[Slot] {
        &self.0
    }
}

impl Default for MixPattern {
    /// One episode followed by four songs: `PMMMM`.
    fn default() -> Self {
        let mut slots = vec![Slot::Podcast];
        slots.extend([Slot::Music; 4]);
        MixPattern(slots)
    }
}

/// Lets a pattern be written as `"PMMMM".parse::<MixPattern>()`.
impl FromStr for MixPattern {
    type Err = PatternError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.is_empty() {
            return Err(PatternError::Empty);
        }

        let mut slots = Vec::with_capacity(text.len());
        for (index, letter) in text.chars().enumerate() {
            let slot = match letter {
                'P' | 'p' => Slot::Podcast,
                'M' | 'm' => Slot::Music,
                found => {
                    return Err(PatternError::InvalidChar {
                        found,
                        position: index + 1,
                    });
                }
            };
            slots.push(slot);
        }
        Ok(MixPattern(slots))
    }
}

impl TryFrom<String> for MixPattern {
    type Error = PatternError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for MixPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for slot in &self.0 {
            f.write_str(match slot {
                Slot::Podcast => "P",
                Slot::Music => "M",
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Slot::{Music, Podcast};

    #[test]
    fn parses_letters_in_either_case() {
        let pattern: MixPattern = "PmMp".parse().unwrap();
        assert_eq!(pattern.slots(), [Podcast, Music, Music, Podcast]);
    }

    #[test]
    fn ignores_surrounding_whitespace() {
        let pattern: MixPattern = "  PM\n".parse().unwrap();
        assert_eq!(pattern.slots(), [Podcast, Music]);
    }

    #[test]
    fn rejects_an_empty_pattern() {
        assert_eq!("".parse::<MixPattern>(), Err(PatternError::Empty));
        assert_eq!("   ".parse::<MixPattern>(), Err(PatternError::Empty));
    }

    #[test]
    fn rejects_other_letters_and_says_where() {
        let error = "PMXM".parse::<MixPattern>().unwrap_err();
        assert_eq!(
            error,
            PatternError::InvalidChar {
                found: 'X',
                position: 3
            }
        );
        assert_eq!(
            error.to_string(),
            "mix pattern has 'X' at position 3; only P and M are allowed"
        );
    }

    #[test]
    fn default_is_one_episode_then_four_songs() {
        assert_eq!(MixPattern::default().to_string(), "PMMMM");
    }

    #[test]
    fn prints_back_what_was_parsed() {
        let pattern: MixPattern = "mmmpmmmm".parse().unwrap();
        assert_eq!(pattern.to_string(), "MMMPMMMM");
    }
}
