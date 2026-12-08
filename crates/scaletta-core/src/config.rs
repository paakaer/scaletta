use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::error::{Error, Result};

/// The redirect address used when the configuration does not name one. It
/// has to be registered on the app's page in the Spotify developer dashboard.
pub const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:8888/callback";

/// Environment variables that override the configuration file.
pub const ENV_DIR: &str = "SCALETTA_DIR";
pub const ENV_CLIENT_ID: &str = "SCALETTA_CLIENT_ID";
pub const ENV_CLIENT_SECRET: &str = "SCALETTA_CLIENT_SECRET";

/// Where scaletta keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    dir: PathBuf,
}

impl Paths {
    /// `$SCALETTA_DIR` if it is set, otherwise a `scaletta` folder inside the
    /// user's configuration folder (`~/.config` on Linux).
    pub fn locate() -> Result<Self> {
        if let Some(dir) = std::env::var_os(ENV_DIR).filter(|dir| !dir.is_empty()) {
            return Ok(Paths::in_dir(dir));
        }
        let base = dirs::config_dir().ok_or_else(|| {
            Error::Config(format!(
                "could not find your configuration folder; set {ENV_DIR} to a folder of your choice"
            ))
        })?;
        Ok(Paths::in_dir(base.join("scaletta")))
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Paths { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Settings written by the user.
    pub fn config_file(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    /// The Spotify login, written by `scaletta auth login`.
    pub fn token_file(&self) -> PathBuf {
        self.dir.join("token.json")
    }

    /// A file of the given name in scaletta's folder. Features use this for
    /// what they need to remember between runs.
    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

/// The settings scaletta runs with.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub spotify: SpotifyConfig,
    /// The file the settings came from. It may not exist.
    path: PathBuf,
    /// The other top-level tables of the file, not yet interpreted. Each
    /// feature reads its own with [`Config::section`].
    sections: toml::Table,
}

/// The Spotify developer app scaletta acts as.
#[derive(Clone, PartialEq, Eq)]
pub struct SpotifyConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    /// Two-letter country code used when looking things up, for example `IT`.
    pub market: Option<String>,
}

/// Written by hand so the secret can never end up in a log or error message.
impl fmt::Debug for SpotifyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpotifyConfig")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<hidden>")
            .field("redirect_uri", &self.redirect_uri)
            .field("market", &self.market)
            .finish()
    }
}

/// The shape of `config.toml`. Everything is optional here because values
/// may also come from the environment; `Config` is the checked result.
#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    spotify: SpotifySection,
    /// `flatten` collects every table that is not named above.
    #[serde(flatten)]
    sections: toml::Table,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpotifySection {
    client_id: Option<String>,
    client_secret: Option<String>,
    redirect_uri: Option<String>,
    market: Option<String>,
}

/// Reads the settings file as text. Returns `None` when there is no file.
fn read_config_file(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::File {
            action: "read",
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Reads one table of `config.toml` and nothing else.
///
/// [`Config::load`] insists on complete Spotify settings. This does not, so
/// it suits the parts of the program that must keep working when those are
/// missing or wrong, such as sending an alert about exactly that.
pub fn load_section<T: DeserializeOwned>(paths: &Paths, name: &str) -> Result<Option<T>> {
    let path = paths.config_file();
    let Some(text) = read_config_file(&path)? else {
        return Ok(None);
    };
    let invalid = |message: String| Error::FileFormat {
        path: path.clone(),
        message,
    };

    let file: toml::Table =
        toml::from_str(&text).map_err(|error| invalid(error.to_string().trim_end().to_string()))?;
    let Some(table) = file.get(name) else {
        return Ok(None);
    };
    let parsed = table.clone().try_into().map_err(|error: toml::de::Error| {
        invalid(format!("in [{name}]: {}", error.to_string().trim_end()))
    })?;
    Ok(Some(parsed))
}

impl Config {
    /// Reads `config.toml` (if there is one) and the environment.
    pub fn load(paths: &Paths) -> Result<Self> {
        let path = paths.config_file();
        let text = read_config_file(&path)?;
        Config::from_sources(text.as_deref(), &path, |name| std::env::var(name).ok())
    }

    /// The same as [`Config::load`] with the file contents and the
    /// environment passed in, so it can be tested without touching either.
    fn from_sources(
        file_text: Option<&str>,
        path: &Path,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let file: ConfigFile = match file_text {
            Some(text) => toml::from_str(text).map_err(|error| Error::FileFormat {
                path: path.to_path_buf(),
                message: error.to_string().trim_end().to_string(),
            })?,
            None => ConfigFile::default(),
        };

        // A value from the environment wins over the file; empty counts as unset.
        let setting = |variable: &str, from_file: Option<String>| -> Option<String> {
            env(variable)
                .or(from_file)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let missing = |what: &str, key: &str, variable: &str| {
            Error::Config(format!(
                "no Spotify {what}. Put `{key} = \"...\"` under `[spotify]` in {}, or set {variable}",
                path.display()
            ))
        };

        let client_id = setting(ENV_CLIENT_ID, file.spotify.client_id)
            .ok_or_else(|| missing("client ID", "client_id", ENV_CLIENT_ID))?;
        let client_secret = setting(ENV_CLIENT_SECRET, file.spotify.client_secret)
            .ok_or_else(|| missing("client secret", "client_secret", ENV_CLIENT_SECRET))?;
        let redirect_uri = file
            .spotify
            .redirect_uri
            .unwrap_or_else(|| DEFAULT_REDIRECT_URI.to_string());
        let market = file
            .spotify
            .market
            .map(parse_market)
            .transpose()
            .map_err(|error| Error::FileFormat {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;

        Ok(Config {
            spotify: SpotifyConfig {
                client_id,
                client_secret,
                redirect_uri,
                market,
            },
            path: path.to_path_buf(),
            sections: file.sections,
        })
    }

    /// The file the settings came from, for use in messages.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads one feature's table, for example `[dailydrive]`, into the type
    /// that feature defines for it. Returns `None` when the file has no such
    /// table.
    ///
    /// This keeps the core crate from having to know every feature: a new
    /// feature brings its own settings type and asks for its own table.
    pub fn section<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let Some(table) = self.sections.get(name) else {
            return Ok(None);
        };
        let parsed = table
            .clone()
            .try_into()
            .map_err(|error| Error::FileFormat {
                path: self.path.clone(),
                message: format!("in [{name}]: {}", error.to_string().trim_end()),
            })?;
        Ok(Some(parsed))
    }
}

/// Checks a country code such as `it` and returns it in upper case.
pub fn parse_market(text: impl AsRef<str>) -> Result<String> {
    let text = text.as_ref().trim();
    if text.len() == 2 && text.chars().all(|letter| letter.is_ascii_alphabetic()) {
        Ok(text.to_ascii_uppercase())
    } else {
        Err(Error::InvalidMarket {
            input: text.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/somewhere/config.toml";

    fn load(file: Option<&str>, env: &[(&str, &str)]) -> Result<Config> {
        Config::from_sources(file, Path::new(PATH), |name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn reads_the_file() {
        let config = load(
            Some(
                r#"
                [spotify]
                client_id = "id-from-file"
                client_secret = "secret-from-file"
                redirect_uri = "http://127.0.0.1:9000/done"
                market = "it"
                "#,
            ),
            &[],
        )
        .unwrap();

        assert_eq!(config.spotify.client_id, "id-from-file");
        assert_eq!(config.spotify.client_secret, "secret-from-file");
        assert_eq!(config.spotify.redirect_uri, "http://127.0.0.1:9000/done");
        assert_eq!(config.spotify.market.as_deref(), Some("IT"));
    }

    #[test]
    fn environment_overrides_the_file_and_works_without_one() {
        let env = [(ENV_CLIENT_ID, "id-from-env"), (ENV_CLIENT_SECRET, "s3")];

        let config = load(None, &env).unwrap();
        assert_eq!(config.spotify.client_id, "id-from-env");
        assert_eq!(config.spotify.redirect_uri, DEFAULT_REDIRECT_URI);
        assert_eq!(config.spotify.market, None);

        let file = "[spotify]\nclient_id = \"id-from-file\"\nclient_secret = \"x\"";
        let config = load(Some(file), &env).unwrap();
        assert_eq!(config.spotify.client_id, "id-from-env");
        assert_eq!(config.spotify.client_secret, "s3");
    }

    #[test]
    fn missing_credentials_say_where_to_put_them() {
        let message = load(None, &[]).unwrap_err().to_string();
        assert!(message.contains("client_id"), "{message}");
        assert!(message.contains(PATH), "{message}");
        assert!(message.contains(ENV_CLIENT_ID), "{message}");

        let message = load(
            Some("[spotify]\nclient_id = \"id\""),
            &[(ENV_CLIENT_SECRET, " ")],
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("client_secret"), "{message}");
    }

    #[test]
    fn misspelled_keys_are_reported() {
        let error = load(Some("[spotify]\nclinet_id = \"id\""), &[]).unwrap_err();
        assert!(matches!(error, Error::FileFormat { .. }), "{error}");
        assert!(error.to_string().contains("clinet_id"), "{error}");
    }

    #[test]
    fn features_read_their_own_section() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Demo {
            volume: u8,
        }
        let env = [(ENV_CLIENT_ID, "id"), (ENV_CLIENT_SECRET, "secret")];

        let config = load(Some("[demo]\nvolume = 7"), &env).unwrap();
        assert_eq!(
            config.section::<Demo>("demo").unwrap(),
            Some(Demo { volume: 7 })
        );
        assert_eq!(config.section::<Demo>("other").unwrap(), None);

        let config = load(Some("[demo]\nvolum = 7"), &env).unwrap();
        let message = config.section::<Demo>("demo").unwrap_err().to_string();
        assert!(message.contains(PATH), "{message}");
        assert!(message.contains("in [demo]"), "{message}");
        assert!(message.contains("volum"), "{message}");
    }

    #[test]
    fn one_section_can_be_read_without_the_spotify_settings() {
        #[derive(Debug, PartialEq, Deserialize)]
        struct Demo {
            volume: u8,
        }
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(folder.path());

        // No file at all.
        assert_eq!(load_section::<Demo>(&paths, "demo").unwrap(), None);

        // A file with no [spotify] table, which `Config::load` would refuse.
        std::fs::write(paths.config_file(), "[demo]\nvolume = 7").unwrap();
        assert_eq!(
            load_section::<Demo>(&paths, "demo").unwrap(),
            Some(Demo { volume: 7 })
        );
        assert_eq!(load_section::<Demo>(&paths, "other").unwrap(), None);

        std::fs::write(paths.config_file(), "[demo]\nvolume = \"loud\"").unwrap();
        let message = load_section::<Demo>(&paths, "demo")
            .unwrap_err()
            .to_string();
        assert!(message.contains("in [demo]"), "{message}");
    }

    #[test]
    fn market_must_be_a_country_code() {
        assert_eq!(parse_market(" it ").unwrap(), "IT");
        assert!(parse_market("Italy").is_err());
        assert!(parse_market("1T").is_err());

        let file = "[spotify]\nclient_id = \"a\"\nclient_secret = \"b\"\nmarket = \"Italy\"";
        let message = load(Some(file), &[]).unwrap_err().to_string();
        assert!(message.contains(PATH), "{message}");
        assert!(message.contains("two-letter country code"), "{message}");
    }

    #[test]
    fn debug_output_hides_the_secret() {
        let env = [(ENV_CLIENT_ID, "id"), (ENV_CLIENT_SECRET, "hunter2")];
        let shown = format!("{:?}", load(None, &env).unwrap());
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("<hidden>"), "{shown}");
    }

    #[test]
    fn files_live_in_one_folder() {
        let paths = Paths::in_dir("/data/scaletta");
        assert_eq!(paths.config_file(), Path::new("/data/scaletta/config.toml"));
        assert_eq!(paths.token_file(), Path::new("/data/scaletta/token.json"));
        assert_eq!(paths.file("x.json"), Path::new("/data/scaletta/x.json"));
    }
}
