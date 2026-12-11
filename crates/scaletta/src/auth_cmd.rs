use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use scaletta_core::{
    Authenticator, Config, Paths, SCOPES, TokenStore, USED_SCOPES, UserToken, login, unix_now,
};

use crate::ui;

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Log in to Spotify through the browser.
    Login {
        /// How long to wait for you to approve the login in the browser.
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
    },

    /// Show whether you are logged in and for how much longer.
    Status {
        /// Count it as a failure when the login is missing, expired,
        /// expires within this many days, or lacks a permission a feature
        /// uses. With `--notify`, a scheduled check then warns you in time.
        #[arg(long, value_name = "DAYS")]
        fail_within: Option<u64>,

        /// Say only what the login lacks, if anything. `scaletta update`
        /// asks the newly installed version this, since only that version
        /// knows which permissions it uses.
        #[arg(long, hide = true, conflicts_with = "fail_within")]
        permissions_only: bool,
    },

    /// Forget the saved login.
    Logout,
}

pub fn run(command: AuthCommand) -> Result<()> {
    let paths = Paths::locate()?;
    let store = TokenStore::new(paths.token_file());

    match command {
        AuthCommand::Login { timeout_secs } => {
            let config = Config::load(&paths).context(
                "logging in needs your Spotify app's client ID and secret; \
                 `scaletta setup` asks for them",
            )?;
            let auth = Authenticator::new(&config.spotify);
            let redirect_uri = &config.spotify.redirect_uri;

            // The spinner starts once the link is on screen, and turns
            // while `login` waits for the browser.
            let mut waiting = None;
            let outcome = login(
                &auth,
                redirect_uri,
                SCOPES,
                Duration::from_secs(timeout_secs),
                |link| {
                    println!(
                        "Open this page in a browser on this computer and approve the request:"
                    );
                    println!();
                    println!("  {}", ui::link(link));
                    println!();
                    println!(
                        "{}",
                        ui::dim(format!(
                            "If Spotify shows an error about the redirect URI, add {redirect_uri}\n\
                             to your app in the Spotify developer dashboard and try again."
                        ))
                    );
                    waiting = Some(ui::spinner(format!(
                        "Waiting for you to finish there (up to {timeout_secs} seconds)..."
                    )));
                },
            );
            if let Some(spinner) = waiting {
                spinner.finish_and_clear();
            }
            let token = outcome?;
            store.save(&token)?;

            println!();
            println!(
                "{}",
                ui::success(&format!(
                    "Logged in. The login is saved in {}",
                    store.path().display()
                ))
            );
            println!(
                "Spotify will ask you to log in again in {} days.",
                token.login_days_left(unix_now())
            );
        }
        AuthCommand::Status {
            permissions_only: true,
            ..
        } => {
            // An expired login has to be renewed anyway, which grants
            // every permission, so only a working login gets advice.
            if let Some(token) = store.load()?
                && unix_now() < token.login_expires_at()
            {
                print!("{}", permission_lines(&token, "Run"));
            }
        }
        AuthCommand::Status { fail_within, .. } => {
            let token = store.load()?;
            let now = unix_now();
            // Without the app's settings the login can be neither used nor
            // renewed, so status says so instead of only reading token.json.
            let app_problem = Config::load(&paths).err().map(|error| error.to_string());
            let app_problem = app_problem.as_deref();
            print!("{}", status(token.as_ref(), now, app_problem));
            if let Some(days) = fail_within {
                if let Some(problem) = login_problem(token.as_ref(), now, days, app_problem) {
                    bail!(problem);
                }
            }
        }
        AuthCommand::Logout => {
            if store.clear()? {
                println!(
                    "{}",
                    ui::success(&format!("Logged out. Removed {}", store.path().display()))
                );
            } else {
                println!("There was no saved login.");
            }
        }
    }
    Ok(())
}

/// Says what is wrong with the login if it is missing, over, ends within
/// `days`, cannot be used because the app's settings are missing
/// (`app_problem`), or lacks a permission a feature uses. Returns `None`
/// when it has longer than that to run and nothing is missing.
fn login_problem(
    token: Option<&UserToken>,
    now: u64,
    days: u64,
    app_problem: Option<&str>,
) -> Option<String> {
    let Some(token) = token else {
        return Some("not logged in to Spotify; run `scaletta auth login`".to_string());
    };
    if now >= token.login_expires_at() {
        return Some("the Spotify login has expired; run `scaletta auth login`".to_string());
    }
    if let Some(problem) = app_problem {
        return Some(format!("the Spotify login cannot be used: {problem}"));
    }
    let left = token.login_days_left(now);
    if left <= days {
        return Some(format!(
            "the Spotify login ends in {left} days; run `scaletta auth login` before then"
        ));
    }
    let missing = token.missing_scopes(USED_SCOPES);
    (!missing.is_empty()).then(|| {
        format!(
            "the Spotify login lacks permissions scaletta uses ({}), so some features are \
             left out; run `scaletta auth login` once to grant them",
            missing.join(", ")
        )
    })
}

/// Describes the saved login in words. `app_problem` is why the app's
/// settings could not be read, if they could not.
fn status(token: Option<&UserToken>, now: u64, app_problem: Option<&str>) -> String {
    let Some(token) = token else {
        return "Not logged in. Run `scaletta auth login`.\n".to_string();
    };

    let days_left = token.login_days_left(now);
    if now >= token.login_expires_at() {
        return "The login has expired. Run `scaletta auth login`.\n".to_string();
    }

    let mut report =
        format!("Logged in. Spotify will ask you to log in again in {days_left} days.\n");
    if days_left <= 14 {
        report.push_str("That is soon: run `scaletta auth login` whenever it suits you.\n");
    }

    if let Some(problem) = app_problem {
        report.push_str(&format!(
            "But scaletta cannot use or renew it without your Spotify app's settings: {problem}\n\
             Only the app that made this login can renew it, so put back that app's client ID \
             and secret.\n"
        ));
    }

    let first = if app_problem.is_some() {
        "Then run"
    } else {
        "Run"
    };
    report.push_str(&permission_lines(token, first));
    report
}

/// What the login lacks, in words, or nothing when it has every permission
/// scaletta asks for. `first` starts the sentence that says what to run.
fn permission_lines(token: &UserToken, first: &str) -> String {
    let used = token.missing_scopes(USED_SCOPES);
    if !used.is_empty() {
        format!(
            "This login lacks permissions scaletta now uses ({}), so the features that need \
             them are left out. {first} `scaletta auth login` to grant them.\n",
            used.join(", ")
        )
    } else if !token.missing_scopes(SCOPES).is_empty() {
        format!(
            "This login is older than scaletta's current list of permissions. Everything \
             works, but {} `scaletta auth login` once more so that later versions need no new \
             login.\n",
            first.to_lowercase()
        )
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn token(scopes: &[&str]) -> UserToken {
        UserToken {
            access_token: "a".to_string(),
            refresh_token: "r".to_string(),
            expires_at: 0,
            authorized_at: 0,
            scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
        }
    }

    #[test]
    fn says_so_when_nobody_is_logged_in() {
        assert_eq!(
            status(None, 0, None),
            "Not logged in. Run `scaletta auth login`.\n"
        );
    }

    #[test]
    fn counts_down_the_days_until_the_next_browser_login() {
        let report = status(Some(&token(SCOPES)), 30 * DAY, None);
        assert_eq!(
            report,
            "Logged in. Spotify will ask you to log in again in 150 days.\n"
        );
    }

    #[test]
    fn warns_when_the_login_is_about_to_run_out() {
        let report = status(Some(&token(SCOPES)), 170 * DAY, None);
        assert!(report.contains("in 10 days"), "{report}");
        assert!(report.contains("That is soon"), "{report}");
    }

    #[test]
    fn an_expired_login_is_not_reported_as_logged_in() {
        let report = status(Some(&token(SCOPES)), 180 * DAY, None);
        assert_eq!(
            report,
            "The login has expired. Run `scaletta auth login`.\n"
        );
    }

    #[test]
    fn a_login_with_time_left_is_no_problem() {
        let token = token(SCOPES);
        assert_eq!(login_problem(Some(&token), 30 * DAY, 7, None), None);
        // 172 days in, 8 days are left: still fine for a 7-day warning.
        assert_eq!(login_problem(Some(&token), 172 * DAY - 1, 7, None), None);
    }

    #[test]
    fn a_login_about_to_end_missing_or_over_is_a_problem() {
        let token = token(SCOPES);
        let soon = login_problem(Some(&token), 175 * DAY, 7, None).unwrap();
        assert!(soon.contains("ends in 5 days"), "{soon}");

        let over = login_problem(Some(&token), 200 * DAY, 7, None).unwrap();
        assert!(over.contains("has expired"), "{over}");

        let missing = login_problem(None, 0, 7, None).unwrap();
        assert!(missing.contains("not logged in"), "{missing}");
    }

    #[test]
    fn points_out_permissions_added_since_the_login() {
        let report = status(Some(&token(&["user-top-read"])), DAY, None);
        assert!(report.contains("playlist-modify-private"), "{report}");
        assert!(!report.contains("user-top-read"), "{report}");

        let problem = login_problem(Some(&token(&["user-top-read"])), DAY, 7, None).unwrap();
        assert!(problem.contains("user-library-read"), "{problem}");
    }

    #[test]
    fn permissions_only_asked_for_ahead_are_advice_not_a_problem() {
        let token = token(USED_SCOPES);
        let report = status(Some(&token), DAY, None);
        assert!(report.contains("Everything works"), "{report}");
        assert!(report.contains("run `scaletta auth login`"), "{report}");
        assert!(!report.contains("ugc-image-upload"), "{report}");
        assert_eq!(login_problem(Some(&token), DAY, 7, None), None);
    }

    #[test]
    fn a_login_with_every_permission_has_nothing_to_report() {
        assert_eq!(permission_lines(&token(SCOPES), "Run"), "");
        assert!(permission_lines(&token(USED_SCOPES), "Run").contains("Everything works"));
    }

    #[test]
    fn a_login_without_the_app_settings_cannot_be_used() {
        let problem = "configuration problem: no Spotify client ID";
        let report = status(Some(&token(&["user-top-read"])), DAY, Some(problem));
        assert!(report.contains("cannot use or renew it"), "{report}");
        assert!(report.contains(problem), "{report}");
        assert!(
            report.contains("Then run `scaletta auth login`"),
            "{report}"
        );

        let failure = login_problem(Some(&token(SCOPES)), DAY, 7, Some(problem)).unwrap();
        assert!(failure.contains("cannot be used"), "{failure}");
        assert!(failure.contains(problem), "{failure}");
    }
}
