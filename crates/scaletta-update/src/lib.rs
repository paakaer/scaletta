//! Keeping scaletta up to date: finds the newest release on GitHub, checks
//! the download against its published checksum, and puts the new program in
//! place of the running one.
//!
//! How the pieces fit together:
//!
//! 1. [`Releases::latest`] asks GitHub which release is the newest.
//! 2. [`Releases::download`] fetches the `.tar.gz` for this machine and its
//!    `.sha256`, checks one against the other and unpacks the program.
//! 3. [`Install`] writes the new program next to the old one, makes sure it
//!    starts and reports the expected version, then renames it over the old
//!    one in a single step.
//!
//! [`notice`] decides how often to look for a new release on its own, so a
//! line can tell the user about it without slowing every command down.
//!
//! Nothing here prints or asks questions; the binary does that.

mod error;
mod install;
pub mod notice;
mod release;
mod version;

pub use error::{Error, Result};
pub use install::{Install, InstallKind, install_kind};
pub use release::{API_URL, Asset, Release, Releases, target};
pub use version::Version;

/// The version of the program that is running, from `Cargo.toml`.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml holds a version like 1.2.3")
}
