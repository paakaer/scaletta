use std::time::Duration;

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// Builds the HTTP client used for every request to Spotify.
///
/// An `Agent` keeps connections open between requests and is cheap to clone;
/// clones share the same connection pool.
pub(crate) fn new_agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // Hand 4xx and 5xx answers back as ordinary responses, so the caller
        // can read Spotify's error message instead of getting a bare status.
        .http_status_as_error(false)
        // Trust the certificates the operating system trusts. This is what
        // makes the program work behind a company or cloud HTTPS proxy.
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent(concat!("scaletta/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}
