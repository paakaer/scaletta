use url::Url;

use crate::error::{Error, Result};

/// Extracts a Spotify ID from whatever the user has at hand.
///
/// `kind` is what the ID should point at: `show`, `playlist`, and so on.
/// Three spellings are accepted:
///
/// - the bare ID: `6BRSvIBNQnB68GuoXJRCnQ`
/// - a share link: `https://open.spotify.com/show/6BRSvIBNQnB68GuoXJRCnQ?si=abc`
/// - a URI: `spotify:show:6BRSvIBNQnB68GuoXJRCnQ`
///
/// The result contains only letters and digits, so it is safe to put into a
/// request path.
pub fn spotify_id(input: &str, kind: &'static str) -> Result<String> {
    let text = input.trim();

    let candidate: Option<String> = if let Some(rest) = text.strip_prefix("spotify:") {
        rest.strip_prefix(kind)
            .and_then(|rest| rest.strip_prefix(':'))
            .map(str::to_string)
    } else if text.contains("://") {
        id_from_link(text, kind)
    } else {
        Some(text.to_string())
    };

    candidate
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
        .ok_or_else(|| Error::InvalidId {
            input: input.to_string(),
            kind,
        })
}

/// Finds the path segment after `/<kind>/`. Links may carry a language
/// prefix, as in `https://open.spotify.com/intl-it/show/<id>`.
fn id_from_link(link: &str, kind: &str) -> Option<String> {
    let url = Url::parse(link).ok()?;
    let mut segments = url.path_segments()?;
    segments.find(|segment| *segment == kind)?;
    segments.next().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "6BRSvIBNQnB68GuoXJRCnQ";

    #[test]
    fn accepts_a_bare_id() {
        assert_eq!(spotify_id(ID, "show").unwrap(), ID);
        assert_eq!(spotify_id(&format!("  {ID}\n"), "show").unwrap(), ID);
    }

    #[test]
    fn accepts_share_links() {
        for link in [
            format!("https://open.spotify.com/show/{ID}"),
            format!("https://open.spotify.com/show/{ID}?si=0123abcd"),
            format!("https://open.spotify.com/intl-it/show/{ID}?si=0123abcd"),
        ] {
            assert_eq!(spotify_id(&link, "show").unwrap(), ID, "{link}");
        }
    }

    #[test]
    fn accepts_uris() {
        assert_eq!(
            spotify_id(&format!("spotify:show:{ID}"), "show").unwrap(),
            ID
        );
    }

    #[test]
    fn refuses_the_wrong_kind_and_anything_odd() {
        for input in [
            format!("spotify:playlist:{ID}"),
            format!("https://open.spotify.com/playlist/{ID}"),
            "https://open.spotify.com/show/".to_string(),
            "../me".to_string(),
            "abc/def".to_string(),
            "abc?x=1".to_string(),
            String::new(),
        ] {
            let error = spotify_id(&input, "show").unwrap_err();
            assert!(
                matches!(error, Error::InvalidId { .. }),
                "{input:?}: {error}"
            );
        }
    }
}
