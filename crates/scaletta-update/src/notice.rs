//! The "a new version is out" line.
//!
//! Looking on GitHub takes a moment, and works only with a network, so it
//! happens at most once a day. What was found is remembered in a small file
//! in scaletta's folder, and the line is shown from that memory in between.
//! The binary reads and writes the file and decides whether anyone is
//! watching; this module holds the rules.

use serde::{Deserialize, Serialize};

use crate::version::Version;

/// The file in scaletta's folder that remembers the last look.
pub const FILE: &str = "update-check.json";

/// How long one look at GitHub counts for.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

/// The `[update]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Look for new releases now and then, and say when there is one.
    #[serde(default = "yes")]
    pub check: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { check: true }
    }
}

fn yes() -> bool {
    true
}

/// What the last look at GitHub found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCheck {
    /// Seconds since 1970, in UTC.
    pub checked_at: u64,
    /// The newest version then, or `None` if GitHub could not be asked.
    pub latest: Option<String>,
}

/// Whether it is time to look again. A time in the future means the clock
/// was changed, so the memory is not trusted.
pub fn due(last: Option<&LastCheck>, now: u64) -> bool {
    match last {
        None => true,
        Some(last) => last.checked_at > now || now - last.checked_at >= CHECK_EVERY_SECS,
    }
}

/// The version to tell the user about, if the last look found one newer
/// than `current`.
pub fn newer(last: &LastCheck, current: Version) -> Option<Version> {
    let latest = Version::parse(last.latest.as_deref()?).ok()?;
    (latest > current).then_some(latest)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_765_000_000;

    fn check(at: u64, latest: Option<&str>) -> LastCheck {
        LastCheck {
            checked_at: at,
            latest: latest.map(str::to_string),
        }
    }

    #[test]
    fn looks_at_most_once_a_day() {
        assert!(due(None, NOW));
        assert!(!due(Some(&check(NOW - 60, None)), NOW));
        assert!(!due(Some(&check(NOW - CHECK_EVERY_SECS + 1, None)), NOW));
        assert!(due(Some(&check(NOW - CHECK_EVERY_SECS, None)), NOW));
        assert!(due(Some(&check(NOW + 3600, None)), NOW));
    }

    #[test]
    fn tells_only_about_newer_versions() {
        let current = Version::parse("0.2.0").unwrap();
        assert_eq!(
            newer(&check(NOW, Some("v0.3.0")), current),
            Some(Version::parse("0.3.0").unwrap())
        );
        assert_eq!(newer(&check(NOW, Some("v0.2.0")), current), None);
        assert_eq!(newer(&check(NOW, Some("v0.1.9")), current), None);
        assert_eq!(newer(&check(NOW, None), current), None);
        assert_eq!(newer(&check(NOW, Some("junk")), current), None);
    }

    #[test]
    fn settings_default_to_checking() {
        let settings: Settings = toml_like("{}");
        assert!(settings.check);
        let settings: Settings = toml_like(r#"{"check": false}"#);
        assert!(!settings.check);
    }

    /// The crate has no TOML reader; JSON goes through the same derive.
    fn toml_like(json: &str) -> Settings {
        serde_json::from_str(json).unwrap()
    }
}
