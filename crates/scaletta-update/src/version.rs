use std::fmt;

use crate::error::{Error, Result};

/// A release version, such as 0.2.0.
///
/// `derive(PartialOrd, Ord)` compares the fields in the order they are
/// declared, so 0.10.0 is correctly newer than 0.9.3. Comparing the text
/// instead would get that wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Reads `1.2.3` or `v1.2.3`, the way release tags are written.
    pub fn parse(text: &str) -> Result<Version> {
        let bad = || Error::BadVersion(text.to_string());
        let digits = text.trim().strip_prefix('v').unwrap_or(text.trim());
        let mut parts = digits.split('.').map(|part| {
            // `parse` alone would accept "+1"; only plain digits are allowed.
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(bad());
            }
            part.parse::<u64>().map_err(|_| bad())
        });
        let (Some(major), Some(minor), Some(patch), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        Ok(Version {
            major: major?,
            minor: minor?,
            patch: patch?,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions_and_tags() {
        let version = Version::parse("v0.2.0").unwrap();
        assert_eq!(version.to_string(), "0.2.0");
        assert_eq!(Version::parse("10.0.3").unwrap().major, 10);
    }

    #[test]
    fn refuses_anything_else() {
        for text in ["", "1.2", "1.2.3.4", "1.x.3", "1.2.+3", "1.2.3-beta"] {
            assert!(Version::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn compares_by_number_not_by_text() {
        let parse = |text| Version::parse(text).unwrap();
        assert!(parse("0.10.0") > parse("0.9.3"));
        assert!(parse("1.0.0") > parse("0.99.99"));
        assert!(parse("0.2.1") > parse("0.2.0"));
        assert_eq!(parse("v0.2.0"), parse("0.2.0"));
    }
}
