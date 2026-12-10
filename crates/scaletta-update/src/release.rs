use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig};

use crate::error::{Error, Result};
use crate::version::Version;

/// GitHub's API. Tests point [`Releases`] at a local fake instead.
pub const API_URL: &str = "https://api.github.com";

/// Where the releases are published.
const REPOSITORY: &str = "paakaer/scaletta";

/// A download larger than this is refused rather than kept in memory. The
/// program is about 4 MB packed.
const DOWNLOAD_LIMIT: u64 = 200 * 1024 * 1024;

/// One published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The tag it was published under, such as `v0.2.0`.
    pub tag: String,
    /// The release's page on GitHub, which says what changed.
    pub page: String,
    pub assets: Vec<Asset>,
}

/// A file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
}

/// The part of GitHub's answer that is used.
#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// The name the release workflow gives the download for this machine, such
/// as `linux-x86_64`, or `None` where no download is built.
///
/// `std::env::consts` holds the system and processor the program was built
/// for, decided when compiling, much like `#ifdef __linux__` in C.
pub fn target() -> Option<&'static str> {
    target_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn target_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

/// Talks to GitHub about scaletta's releases.
pub struct Releases {
    agent: Agent,
    api_url: String,
}

impl Releases {
    /// Gives up on any request, download included, after `timeout`.
    pub fn new(timeout: Duration) -> Self {
        Releases::with_api_url(API_URL, timeout)
    }

    /// The same, against another address. Tests use a local fake.
    pub fn with_api_url(api_url: &str, timeout: Duration) -> Self {
        let agent = Agent::config_builder()
            .timeout_global(Some(timeout))
            // Hand 4xx and 5xx back as ordinary answers, so the status can be
            // turned into a useful message.
            .http_status_as_error(false)
            // The operating system's certificates, as for Spotify.
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            // GitHub refuses requests without one.
            .user_agent(concat!("scaletta/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Releases {
            agent,
            api_url: api_url.trim_end_matches('/').to_string(),
        }
    }

    /// The newest published release. Drafts and pre-releases are left out
    /// by GitHub itself.
    pub fn latest(&self) -> Result<Release> {
        let url = format!("{}/repos/{REPOSITORY}/releases/latest", self.api_url);
        let mut response = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .call()?;
        if response.status() == 404 {
            return Err(Error::NoRelease);
        }
        check_status(&response, "the newest release")?;

        let json: ReleaseJson = response
            .body_mut()
            .read_json()
            .map_err(|error| Error::Format(error.to_string()))?;
        Ok(Release {
            version: Version::parse(&json.tag_name)?,
            tag: json.tag_name,
            page: json.html_url,
            assets: json.assets,
        })
    }

    /// Downloads the release for `target`, checks it against the published
    /// SHA-256 checksum and returns the program inside it.
    pub fn download(&self, release: &Release, target: &str) -> Result<Vec<u8>> {
        let archive_name = format!("scaletta-{target}.tar.gz");
        let checksum_name = format!("{archive_name}.sha256");
        let find = |name: &str| {
            release
                .assets
                .iter()
                .find(|asset| asset.name == name)
                .ok_or_else(|| Error::NoAsset {
                    tag: release.tag.clone(),
                    target: target.to_string(),
                })
        };
        let archive_asset = find(&archive_name)?;
        let checksum_asset = find(&checksum_name)?;

        let checksum_file = self.fetch(checksum_asset)?;
        let expected = parse_checksum(&checksum_file)?;
        let archive = self.fetch(archive_asset)?;
        verify(&archive, &expected)?;
        unpack(&archive)
    }

    /// The contents of one asset. GitHub answers with a redirect to where
    /// the file is stored, which `ureq` follows.
    fn fetch(&self, asset: &Asset) -> Result<Vec<u8>> {
        let mut response = self.agent.get(&asset.url).call()?;
        check_status(&response, &asset.name)?;
        Ok(response
            .body_mut()
            .with_config()
            .limit(DOWNLOAD_LIMIT)
            .read_to_vec()?)
    }
}

/// Turns an error status into an [`Error`]. GitHub allows 60 requests an
/// hour without a login, and says when they are used up.
fn check_status<B>(response: &Response<B>, what: &str) -> Result<()> {
    let status = response.status().as_u16();
    if status < 400 {
        return Ok(());
    }
    let used_up = response
        .headers()
        .get("x-ratelimit-remaining")
        .is_some_and(|remaining| remaining == "0");
    if status == 429 || (status == 403 && used_up) {
        return Err(Error::RateLimited);
    }
    Err(Error::Status {
        status,
        what: what.to_string(),
    })
}

/// Reads a `.sha256` file as `sha256sum` writes it: the checksum in hex,
/// then the file name.
fn parse_checksum(file: &[u8]) -> Result<String> {
    let text = String::from_utf8_lossy(file);
    let hex = text.split_whitespace().next().unwrap_or("").to_lowercase();
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Format("the .sha256 file holds no checksum".into()));
    }
    Ok(hex)
}

fn verify(archive: &[u8], expected: &str) -> Result<()> {
    let actual = sha256_hex(archive);
    if actual != expected {
        return Err(Error::ChecksumMismatch {
            expected: expected.to_string(),
            actual,
        });
    }
    Ok(())
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Finds the file named `scaletta` in a `.tar.gz` and returns its contents.
/// The archive is read in memory; nothing is written to disk here, so a
/// crafted archive cannot place files anywhere.
fn unpack(archive: &[u8]) -> Result<Vec<u8>> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let is_program = entry.header().entry_type().is_file()
            && entry
                .path()?
                .file_name()
                .is_some_and(|name| name == "scaletta");
        if is_program {
            let mut program = Vec::new();
            entry.read_to_end(&mut program)?;
            return Ok(program);
        }
    }
    Err(Error::NotInArchive)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mockito::Server;

    /// A `.tar.gz` holding one file, made the way the release workflow does.
    pub(crate) fn tar_gz(name: &str, contents: &[u8]) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        builder.append_data(&mut header, name, contents).unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn releases(server: &Server) -> Releases {
        Releases::with_api_url(&server.url(), Duration::from_secs(5))
    }

    fn release_json(server: &Server, tag: &str) -> String {
        let base = server.url();
        format!(
            r#"{{
                "tag_name": "{tag}",
                "html_url": "https://github.com/paakaer/scaletta/releases/tag/{tag}",
                "draft": false,
                "assets": [
                    {{"name": "scaletta-linux-x86_64.tar.gz",
                      "browser_download_url": "{base}/dl/scaletta-linux-x86_64.tar.gz"}},
                    {{"name": "scaletta-linux-x86_64.tar.gz.sha256",
                      "browser_download_url": "{base}/dl/scaletta-linux-x86_64.tar.gz.sha256"}}
                ]
            }}"#
        )
    }

    const LATEST: &str = "/repos/paakaer/scaletta/releases/latest";

    #[test]
    fn knows_the_downloads_the_workflow_builds() {
        assert_eq!(target_for("linux", "x86_64"), Some("linux-x86_64"));
        assert_eq!(target_for("linux", "aarch64"), Some("linux-arm64"));
        assert_eq!(target_for("macos", "aarch64"), None);
        assert_eq!(target_for("windows", "x86_64"), None);
    }

    #[test]
    fn reads_the_newest_release() {
        let mut server = Server::new();
        let mock = server
            .mock("GET", LATEST)
            .match_header("accept", "application/vnd.github+json")
            .with_body(release_json(&server, "v0.3.0"))
            .create();

        let release = releases(&server).latest().unwrap();
        mock.assert();
        assert_eq!(release.version, Version::parse("0.3.0").unwrap());
        assert_eq!(release.tag, "v0.3.0");
        assert!(release.page.ends_with("/tag/v0.3.0"));
        assert_eq!(release.assets.len(), 2);
    }

    #[test]
    fn no_release_and_rate_limits_are_explained() {
        let mut server = Server::new();
        let missing = server.mock("GET", LATEST).with_status(404).create();
        assert!(matches!(releases(&server).latest(), Err(Error::NoRelease)));
        missing.remove();

        let limited = server
            .mock("GET", LATEST)
            .with_status(403)
            .with_header("x-ratelimit-remaining", "0")
            .create();
        assert!(matches!(
            releases(&server).latest(),
            Err(Error::RateLimited)
        ));
        limited.remove();

        server.mock("GET", LATEST).with_status(500).create();
        let error = releases(&server).latest().unwrap_err();
        assert_eq!(
            error.to_string(),
            "GitHub answered 500 for the newest release"
        );
    }

    #[test]
    fn downloads_checks_and_unpacks_the_program() {
        let mut server = Server::new();
        server
            .mock("GET", LATEST)
            .with_body(release_json(&server, "v0.3.0"))
            .create();
        let archive = tar_gz("scaletta", b"new program");
        let checksum = format!("{}  scaletta-linux-x86_64.tar.gz\n", sha256_hex(&archive));
        server
            .mock("GET", "/dl/scaletta-linux-x86_64.tar.gz")
            .with_body(&archive)
            .create();
        server
            .mock("GET", "/dl/scaletta-linux-x86_64.tar.gz.sha256")
            .with_body(checksum)
            .create();

        let releases = releases(&server);
        let release = releases.latest().unwrap();
        let program = releases.download(&release, "linux-x86_64").unwrap();
        assert_eq!(program, b"new program");
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_is_refused() {
        let mut server = Server::new();
        server
            .mock("GET", LATEST)
            .with_body(release_json(&server, "v0.3.0"))
            .create();
        server
            .mock("GET", "/dl/scaletta-linux-x86_64.tar.gz")
            .with_body(tar_gz("scaletta", b"tampered"))
            .create();
        server
            .mock("GET", "/dl/scaletta-linux-x86_64.tar.gz.sha256")
            .with_body(format!("{}  x\n", sha256_hex(b"something else")))
            .create();

        let releases = releases(&server);
        let release = releases.latest().unwrap();
        assert!(matches!(
            releases.download(&release, "linux-x86_64"),
            Err(Error::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn a_missing_download_names_the_machine() {
        let mut server = Server::new();
        server
            .mock("GET", LATEST)
            .with_body(release_json(&server, "v0.3.0"))
            .create();
        let releases = releases(&server);
        let release = releases.latest().unwrap();
        let error = releases.download(&release, "linux-arm64").unwrap_err();
        assert!(error.to_string().contains("(linux-arm64)"), "{error}");
    }

    #[test]
    fn checksum_files_are_read_as_sha256sum_writes_them() {
        let hex = "a".repeat(64);
        assert_eq!(
            parse_checksum(format!("{hex}  f.tar.gz\n").as_bytes()).unwrap(),
            hex
        );
        assert_eq!(
            parse_checksum(format!("{}\n", "A".repeat(64)).as_bytes()).unwrap(),
            hex
        );
        assert!(parse_checksum(b"").is_err());
        assert!(parse_checksum(b"not-a-checksum file").is_err());
    }

    #[test]
    fn an_archive_without_the_program_is_refused() {
        assert!(matches!(
            unpack(&tar_gz("README.md", b"hello")),
            Err(Error::NotInArchive)
        ));
        assert_eq!(unpack(&tar_gz("./scaletta", b"x")).unwrap(), b"x");
    }
}
