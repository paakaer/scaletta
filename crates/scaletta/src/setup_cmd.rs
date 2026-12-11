//! `scaletta setup`: a conversation that ends in a `config.toml`.
//!
//! The conversation ([`converse`]) knows nothing about terminals or about
//! Spotify. It talks to a [`Prompter`] for the questions and to a
//! [`Backend`] for everything that touches the outside world, so the tests
//! can play both parts. [`run`] connects it to the real ones.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use scaletta_core::{
    Authenticator, DEFAULT_REDIRECT_URI, Notifier, NotifyConfig, Paths, Playlist, SCOPES, Show,
    SpotifyConfig, TelegramConfig, TokenStore, format_utc, login, parse_market, spotify_id,
    unix_now, write_atomic,
};
use scaletta_dailydrive::{EpisodeMode, MixPattern};

use crate::prompt::{Prompter, Terminal, ask_until, ask_until_or};
use crate::session;

/// How long the browser login may take.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// Everything the user decided.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    pub spotify: SpotifyConfig,
    pub daily_drive: Option<DailyDriveAnswers>,
    pub notify: Option<NotifyConfig>,
    /// Whether there is a working login once setup is done.
    pub logged_in: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DailyDriveAnswers {
    pub playlist: String,
    pub podcasts: Vec<PodcastAnswer>,
    /// Minutes of podcasts per drive taken in turns from the ones the user
    /// follows, or `None` when they pick their podcasts themselves.
    pub rotation_minutes: Option<u32>,
    pub songs: usize,
    pub top_tracks: bool,
    pub genres: Vec<String>,
    pub pattern: MixPattern,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PodcastAnswer {
    pub show: Show,
    pub pinned: bool,
    pub mode: EpisodeMode,
}

/// What the conversation needs from the outside world.
pub trait Backend {
    /// Asks Spotify whether the app's client ID and secret are valid.
    fn check_credentials(&mut self, spotify: &SpotifyConfig) -> Result<()>;

    /// How many days the saved login still lasts, or `None` when there is
    /// no usable login.
    fn login_days_left(&mut self) -> Option<u64>;

    /// Runs the browser login and saves it. `announce` is called once with
    /// the link the user has to open.
    fn login(&mut self, spotify: &SpotifyConfig, announce: &mut dyn FnMut(&str)) -> Result<()>;

    fn search_shows(&mut self, spotify: &SpotifyConfig, query: &str) -> Result<Vec<Show>>;

    /// Looks up a show from its ID, link or URI.
    fn show(&mut self, spotify: &SpotifyConfig, reference: &str) -> Result<Show>;

    /// All the podcasts the logged-in user follows.
    fn followed_shows(&mut self, spotify: &SpotifyConfig) -> Result<Vec<Show>>;

    /// Creates an empty playlist in the user's library.
    fn create_playlist(&mut self, spotify: &SpotifyConfig, name: &str) -> Result<Playlist>;

    fn send_test_alert(&mut self, notify: &NotifyConfig) -> Result<()>;

    /// A topic name for ntfy that nobody could guess.
    fn suggest_topic(&mut self) -> Result<String>;
}

/// Runs the setup in the terminal and writes the settings file.
pub fn run() -> Result<()> {
    let paths = Paths::locate()?;
    let config_file = paths.config_file();
    let mut prompter = Terminal::new();
    let mut backend = RealBackend {
        paths: paths.clone(),
    };

    let Some(answers) = converse(&mut prompter, &mut backend, &config_file)? else {
        return Ok(());
    };

    let text = render(&answers, unix_now());
    save(&config_file, &text)?;
    prompter.say("");
    prompter.success(&format!("Saved your settings to {}", config_file.display()));
    prompter.say(&next_steps(&answers));
    Ok(())
}

/// Writes the settings, readable only by the user because they hold the
/// app's secret. An existing file is kept as `config.toml.bak`.
fn save(config_file: &Path, text: &str) -> Result<()> {
    if config_file.exists() {
        let backup = config_file.with_extension("toml.bak");
        std::fs::copy(config_file, &backup)
            .with_context(|| format!("could not keep a copy as {}", backup.display()))?;
    }
    write_atomic(config_file, text.as_bytes(), true)
        .with_context(|| format!("could not write {}", config_file.display()))
}

/// The whole conversation. Returns `None` when the user decides not to
/// replace an existing settings file.
pub fn converse(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    config_file: &Path,
) -> Result<Option<Answers>> {
    prompter.heading("scaletta setup");
    prompter.say("");
    prompter.say(&format!(
        "This asks a few questions and writes your settings to\n{}",
        config_file.display()
    ));
    prompter.say("Press Enter to accept a suggested answer.");
    prompter.say("Press Ctrl-C to stop; the settings are only written at the end.");

    if config_file.exists() {
        prompter.say("");
        prompter.say(
            "A settings file is already there. Setup writes a new one from your answers and\n\
             keeps the old one as config.toml.bak. Settings it does not ask about, such as\n\
             [rediscover], are not carried over.",
        );
        if !prompter.confirm("Replace it", false)? {
            prompter.say("Nothing was changed.");
            return Ok(None);
        }
    }

    let spotify = ask_spotify_app(prompter, backend)?;
    let logged_in = ask_login(prompter, backend, &spotify)?;
    let daily_drive = ask_daily_drive(prompter, backend, &spotify, logged_in)?;
    let notify = ask_alerts(prompter, backend)?;

    Ok(Some(Answers {
        spotify,
        daily_drive,
        notify,
        logged_in,
    }))
}

fn ask_spotify_app(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
) -> Result<SpotifyConfig> {
    prompter.say("");
    prompter.heading("Step 1 of 4: your Spotify app");
    prompter.say("");
    prompter.say(&format!(
        "scaletta acts as a Spotify \"developer app\" that you create once:\n\
         \x20 1. Open https://developer.spotify.com/dashboard and create an app.\n\
         \x20 2. As Redirect URI, enter exactly: {DEFAULT_REDIRECT_URI}\n\
         \x20 3. Tick \"Web API\", save, and open the app's Settings."
    ));

    let not_empty = |what: &'static str| {
        move |text: &str| {
            if text.is_empty() {
                Err(format!("The {what} cannot be empty."))
            } else {
                Ok(text.to_string())
            }
        }
    };

    let (client_id, client_secret) = loop {
        let client_id = ask_until(prompter, "Client ID", not_empty("client ID"))?;
        let client_secret = loop {
            let secret = prompter.ask_secret("Client secret")?;
            if !secret.is_empty() {
                break secret;
            }
            prompter.warn("The client secret cannot be empty.");
        };

        prompter.busy("Checking them with Spotify...");
        let candidate = spotify_config(client_id, client_secret, None);
        match backend.check_credentials(&candidate) {
            Ok(()) => {
                prompter.success("They work.");
                break (candidate.client_id, candidate.client_secret);
            }
            Err(error) => {
                prompter.warn(&format!("Spotify did not accept them: {error:#}"));
                if !prompter.confirm("Enter them again", true)? {
                    bail!("setup stopped: the Spotify app's credentials could not be checked");
                }
            }
        }
    };

    let market = ask_until(
        prompter,
        "Your country as a two-letter code such as IT (Enter to skip)",
        |text| {
            if text.is_empty() {
                Ok(None)
            } else {
                parse_market(text)
                    .map(Some)
                    .map_err(|error| error.to_string())
            }
        },
    )?;

    Ok(spotify_config(client_id, client_secret, market))
}

fn spotify_config(
    client_id: String,
    client_secret: String,
    market: Option<String>,
) -> SpotifyConfig {
    SpotifyConfig {
        client_id,
        client_secret,
        redirect_uri: DEFAULT_REDIRECT_URI.to_string(),
        market,
    }
}

/// Returns whether there is a working login afterwards.
fn ask_login(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
) -> Result<bool> {
    prompter.say("");
    prompter.heading("Step 2 of 4: log in to Spotify");
    prompter.say("");

    if let Some(days) = backend.login_days_left() {
        prompter.say(&format!(
            "You are already logged in, for another {days} days."
        ));
        if !prompter.confirm("Log in again anyway", false)? {
            return Ok(true);
        }
    } else if !prompter.confirm("Log in now", true)? {
        prompter.say("You can log in later with `scaletta auth login`.");
        return Ok(false);
    }

    loop {
        // The closure borrows the prompter to show the link while the
        // backend waits for the browser.
        let outcome = backend.login(spotify, &mut |link| {
            prompter.say(&format!(
                "Open this link in a browser on this computer and approve the request:\n\n\
                 \x20 {link}\n\n\
                 On a server without a screen, connect to it with\n\
                 \x20 ssh -L 8888:127.0.0.1:8888 you@your-server\n\
                 and open the link on your own computer.\n\
                 Waiting for you to finish there (up to {} minutes)...",
                LOGIN_TIMEOUT.as_secs() / 60
            ));
        });
        match outcome {
            Ok(()) => {
                prompter.success("Logged in.");
                return Ok(true);
            }
            Err(error) => {
                prompter.warn(&format!("The login did not work: {error:#}"));
                if !prompter.confirm("Try again", true)? {
                    prompter.say("You can log in later with `scaletta auth login`.");
                    return Ok(false);
                }
            }
        }
    }
}

fn ask_daily_drive(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
    logged_in: bool,
) -> Result<Option<DailyDriveAnswers>> {
    prompter.say("");
    prompter.heading("Step 3 of 4: Daily Drive");
    prompter.say("");
    prompter.say(
        "Daily Drive fills a playlist with the newest episodes of your podcasts,\n\
         mixed with music.",
    );
    if !prompter.confirm("Set it up", true)? {
        return Ok(None);
    }

    let playlist = ask_playlist(prompter, backend, spotify, logged_in)?;
    let (podcasts, rotation_minutes) = ask_podcasts(prompter, backend, spotify, logged_in)?;

    prompter.say("");
    let songs = ask_until_or(prompter, "How many songs", "19", |text| {
        match text.parse::<usize>() {
            Ok(count) if count <= 100 => Ok(count),
            _ => Err("Please type a number from 0 to 100.".to_string()),
        }
    })?;

    let (mut top_tracks, mut genres) = (false, Vec::new());
    if songs > 0 {
        top_tracks = prompter.confirm("Take songs from your most played tracks", true)?;
        let typed = prompter
            .ask("Genres to discover new music from, separated by commas (Enter for none)")?;
        genres = typed
            .split(',')
            .map(|genre| genre.trim().to_string())
            .filter(|genre| !genre.is_empty())
            .collect();
    }

    let has_music = songs > 0 && (top_tracks || !genres.is_empty());
    if podcasts.is_empty() && rotation_minutes.is_none() && !has_music {
        prompter.say(
            "That leaves nothing to put in the playlist, so Daily Drive is left out.\n\
             Run `scaletta setup` again to set it up.",
        );
        return Ok(None);
    }
    if !has_music && songs > 0 {
        prompter.say("With no source for songs, the playlist will hold podcasts only.");
    }

    let pattern = ask_until_or(
        prompter,
        "Order of podcasts (P) and songs (M), repeated until they run out",
        &MixPattern::default().to_string(),
        |text| {
            text.parse::<MixPattern>()
                .map_err(|error| error.to_string())
        },
    )?;

    Ok(Some(DailyDriveAnswers {
        playlist,
        podcasts,
        rotation_minutes,
        songs: if has_music { songs } else { 0 },
        top_tracks,
        genres,
        pattern,
    }))
}

fn ask_playlist(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
    logged_in: bool,
) -> Result<String> {
    prompter.say("");
    if logged_in {
        prompter.say("Whatever is in the playlist is replaced on every run.");
        let choice = prompter.choose(
            "Which playlist should it fill?",
            &[
                "Create a new, empty playlist called \"Daily Drive\"",
                "Use a playlist I already have",
            ],
            0,
        )?;
        if choice == 0 {
            prompter.busy("Creating the playlist...");
            match backend.create_playlist(spotify, "Daily Drive") {
                Ok(playlist) => {
                    prompter
                        .success("Created. You will find \"Daily Drive\" in your Spotify library.");
                    return Ok(playlist.id);
                }
                Err(error) => {
                    prompter.warn(&format!("It could not be created: {error:#}"));
                }
            }
        }
    } else {
        prompter.say(
            "Create an empty playlist in Spotify for it. Whatever is in the playlist is\n\
             replaced on every run.",
        );
    }

    ask_until(
        prompter,
        "Playlist link (in Spotify: Share, Copy link)",
        |text| {
            spotify_id(text, "playlist")
                .map(|_| text.to_string())
                .map_err(|error| error.to_string())
        },
    )
}

fn ask_podcasts(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
    logged_in: bool,
) -> Result<(Vec<PodcastAnswer>, Option<u32>)> {
    prompter.say("");
    let mut podcasts: Vec<PodcastAnswer> = Vec::new();

    // Spotify says what someone follows only to that person, logged in.
    let picked = if logged_in {
        pick_followed(prompter, backend, spotify)?
    } else {
        None
    };
    // `None` is "there was no list", which is not the same as picking nothing.
    let listed = picked.is_some();
    let (shows, rotation_minutes) = picked.unwrap_or_default();
    // One question for the whole list, not two for each show: someone who
    // follows thirty podcasts should not have to answer sixty questions.
    if !shows.is_empty() {
        let names: Vec<&str> = shows.iter().map(|show| show.name.as_str()).collect();
        let first = prompter.choose_many(
            "Which of them should play first, before everything else? (Enter for none)",
            &names,
        )?;
        for (position, show) in shows.into_iter().enumerate() {
            prompter.success(&format!("Added {}.", show.name));
            podcasts.push(PodcastAnswer {
                show,
                pinned: first.contains(&position),
                mode: EpisodeMode::Newest,
            });
        }
    }

    prompter.say(if listed {
        "To add a podcast that is not on that list, type part of its name or paste its link."
    } else {
        "Now your podcasts. For each one, type part of its name or paste its link."
    });
    loop {
        let typed = prompter.ask("Podcast (Enter when you have added them all)")?;
        if typed.is_empty() {
            return Ok((podcasts, rotation_minutes));
        }

        let Some(show) = find_show(prompter, backend, spotify, &typed)? else {
            continue;
        };
        add_podcast(prompter, &mut podcasts, show, logged_in)?;
    }
}

/// Asks whether the podcasts the user follows should take turns (the
/// rotation), then shows them and returns the ones the user picks for every
/// drive, in the order picked, with the rotation's minutes if it was chosen.
///
/// `None` means there was no list to pick from: the user follows none, or
/// Spotify could not be asked. Either is said, and setup goes on by name.
fn pick_followed(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
) -> Result<Option<(Vec<Show>, Option<u32>)>> {
    prompter.busy("Looking up the podcasts you follow...");
    let followed = match backend.followed_shows(spotify) {
        Ok(followed) => followed,
        Err(error) => {
            prompter.warn(&format!(
                "The podcasts you follow could not be looked up: {error:#}"
            ));
            return Ok(None);
        }
    };
    if followed.is_empty() {
        prompter
            .say("You do not follow any podcasts on Spotify, so there is no list to pick from.");
        return Ok(None);
    }

    prompter.say(&format!(
        "Now your podcasts. You follow {} on Spotify.",
        followed.len()
    ));
    let rotate = prompter.choose(
        "How should they go in?",
        &[
            "Take turns, more often the ones I listen to most",
            "Every one I pick, every day",
        ],
        0,
    )? == 0;
    let rotation_minutes = if rotate {
        Some(ask_until_or(
            prompter,
            "Minutes of podcasts per drive",
            "60",
            |text| match text.parse::<u32>() {
                Ok(minutes) if (5..=600).contains(&minutes) => Ok(minutes),
                _ => Err("Please type a number of minutes from 5 to 600.".to_string()),
            },
        )?)
    } else {
        None
    };

    let names: Vec<&str> = followed.iter().map(|show| show.name.as_str()).collect();
    let question = if rotate {
        prompter.say(
            "The ones you pick now are in every drive, on top of those minutes; the\n\
             others take turns. A daily news show is a good pick. Enter for none.",
        );
        "Which should be in every drive?"
    } else {
        prompter.say("These are the ones you follow on Spotify.");
        "Which should go in?"
    };
    let chosen = prompter.choose_many(question, &names)?;
    let shows = chosen
        .into_iter()
        .filter_map(|position| followed.get(position).cloned())
        .collect();
    Ok(Some((shows, rotation_minutes)))
}

/// Asks the questions that go with one podcast and puts it on the list. A
/// podcast that is already there is not added a second time.
fn add_podcast(
    prompter: &mut dyn Prompter,
    podcasts: &mut Vec<PodcastAnswer>,
    show: Show,
    logged_in: bool,
) -> Result<()> {
    if podcasts.iter().any(|podcast| podcast.show.id == show.id) {
        prompter.warn(&format!("{} is already on the list.", show.name));
        return Ok(());
    }

    let pinned = prompter.confirm(
        &format!("Always play {} first, before everything else", show.name),
        false,
    )?;
    // The other modes depend on what Spotify knows you have heard,
    // which it only tells a logged-in user.
    let mode = if logged_in {
        let choice = prompter.choose(
            "Which episode of it?",
            &[
                "The newest",
                "The oldest one I have not finished",
                "The newest, but leave it out once I have finished it",
            ],
            0,
        )?;
        [
            EpisodeMode::Newest,
            EpisodeMode::OldestUnplayed,
            EpisodeMode::AlternateIfFinished,
        ][choice]
    } else {
        EpisodeMode::Newest
    };

    prompter.success(&format!("Added {}.", show.name));
    podcasts.push(PodcastAnswer { show, pinned, mode });
    Ok(())
}

/// Turns what the user typed into a show: looked up directly when it is a
/// link, a URI or an ID, searched for otherwise. `None` means nothing was
/// chosen and the question should be asked again.
fn find_show(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
    spotify: &SpotifyConfig,
    typed: &str,
) -> Result<Option<Show>> {
    if is_direct_reference(typed) {
        prompter.busy("Looking it up...");
        return Ok(match backend.show(spotify, typed) {
            Ok(show) => Some(show),
            Err(error) => {
                prompter.warn(&format!("That show could not be found: {error:#}"));
                None
            }
        });
    }

    prompter.busy("Searching Spotify...");
    let found = match backend.search_shows(spotify, typed) {
        Ok(found) => found,
        Err(error) => {
            prompter.warn(&format!("The search did not work: {error:#}"));
            return Ok(None);
        }
    };
    if found.is_empty() {
        prompter.say(&format!(
            "Nothing found for {typed:?}. Try other words, or paste the link."
        ));
        return Ok(None);
    }

    let mut options: Vec<&str> = found.iter().map(|show| show.name.as_str()).collect();
    options.push("None of these");
    // Enter means "none": Spotify's search always finds something, and a
    // stray keypress should not add whatever came first.
    let choice = prompter.choose("Which one?", &options, options.len() - 1)?;
    // `get` returns `None` for the last option, which is not a show.
    Ok(found.get(choice).cloned())
}

/// Whether the text names a show outright, rather than describing one.
fn is_direct_reference(text: &str) -> bool {
    let looks_like_an_id = text.len() == 22 && text.chars().all(|c| c.is_ascii_alphanumeric());
    text.contains("://") || text.starts_with("spotify:") || looks_like_an_id
}

fn ask_alerts(
    prompter: &mut dyn Prompter,
    backend: &mut dyn Backend,
) -> Result<Option<NotifyConfig>> {
    prompter.say("");
    prompter.heading("Step 4 of 4: alerts");
    prompter.say("");
    prompter.say(
        "When scaletta runs on a schedule, nobody sees it fail. It can send you a\n\
         message instead.",
    );
    if !prompter.confirm("Set up alerts", false)? {
        return Ok(None);
    }

    let service = prompter.choose(
        "Through which service?",
        &[
            "ntfy: an app for your phone, no account needed",
            "Telegram: a bot you create",
            "Both",
        ],
        0,
    )?;
    let (wants_ntfy, wants_telegram) = (service != 1, service != 0);

    let mut notify = NotifyConfig::default();
    if wants_ntfy {
        prompter.say("");
        prompter.say(
            "Anyone who knows a topic's name can read its messages, so the name should be\n\
             hard to guess. Here is a random one.",
        );
        let suggestion = format!("https://ntfy.sh/{}", backend.suggest_topic()?);
        let topic = loop {
            let topic = prompter.ask_or("ntfy topic address", &suggestion)?;
            if topic.starts_with("https://") || topic.starts_with("http://") {
                break topic;
            }
            prompter.warn("The address has to start with https://");
        };
        prompter.say("In the ntfy app, subscribe to the last part of that address.");
        notify.ntfy = Some(topic);
    }
    if wants_telegram {
        prompter.say("");
        prompter.say(
            "In Telegram, talk to @BotFather and send /newbot to get a token. Send your new\n\
             bot any message, then open https://api.telegram.org/bot<token>/getUpdates in a\n\
             browser and find the number after \"chat\":{\"id\":",
        );
        let bot_token = loop {
            let token = prompter.ask_secret("Bot token")?;
            if !token.is_empty() {
                break token;
            }
            prompter.warn("The bot token cannot be empty.");
        };
        let chat_id = ask_until(prompter, "Chat ID", |text| {
            if text.is_empty() {
                Err("The chat ID cannot be empty.".to_string())
            } else {
                Ok(text.to_string())
            }
        })?;
        notify.telegram = Some(TelegramConfig { bot_token, chat_id });
    }

    if prompter.confirm("Send a test message now", true)? {
        prompter.busy("Sending...");
        match backend.send_test_alert(&notify) {
            Ok(()) => prompter.success("Sent. Check that it arrived."),
            Err(error) => prompter.warn(&format!(
                "It could not be sent: {error:#}\n\
                 The settings are saved all the same. Correct them in the file, then try\n\
                 `scaletta notify test`."
            )),
        }
    }
    Ok(Some(notify))
}

/// The settings file for these answers.
///
/// Written out by hand rather than generated from the data types, so the
/// file can carry comments and read the way the example file does.
pub fn render(answers: &Answers, now_secs: u64) -> String {
    let mut text = format!(
        "# scaletta settings, written by `scaletta setup` on {}.\n\
         # config.example.toml in the repository describes every setting.\n\
         # Keep this file to yourself: it holds secrets.\n\n",
        format_utc(now_secs)
    );

    text.push_str("[spotify]\n");
    text.push_str(&format!(
        "client_id = {}\n",
        quote(&answers.spotify.client_id)
    ));
    text.push_str(&format!(
        "client_secret = {}\n",
        quote(&answers.spotify.client_secret)
    ));
    if let Some(market) = &answers.spotify.market {
        text.push_str(&format!("market = {}\n", quote(market)));
    }

    if let Some(daily) = &answers.daily_drive {
        text.push_str("\n[dailydrive]\n");
        text.push_str("# The playlist to fill. Its contents are replaced on every run.\n");
        text.push_str(&format!("playlist = {}\n", quote(&daily.playlist)));
        text.push_str(&format!(
            "pattern = {}\n",
            quote(&daily.pattern.to_string())
        ));
        text.push_str(&format!("songs = {}\n", daily.songs));

        for podcast in &daily.podcasts {
            text.push_str("\n[[dailydrive.podcasts]]\n");
            text.push_str(&format!(
                "show = {}\n",
                quote(&format!(
                    "https://open.spotify.com/show/{}",
                    podcast.show.id
                ))
            ));
            text.push_str(&format!("name = {}\n", quote(&podcast.show.name)));
            if podcast.pinned {
                text.push_str("pinned = true\n");
            }
            if podcast.mode != EpisodeMode::Newest {
                text.push_str(&format!("mode = {}\n", quote(podcast.mode.as_str())));
            }
        }

        text.push_str("\n[dailydrive.music]\n");
        text.push_str("# How many of your most played tracks to choose from. 0 turns this off.\n");
        text.push_str(&format!(
            "top_tracks = {}\n",
            if daily.top_tracks { 30 } else { 0 }
        ));
        if !daily.genres.is_empty() {
            let genres: Vec<String> = daily.genres.iter().map(|genre| quote(genre)).collect();
            text.push_str(&format!("genres = [{}]\n", genres.join(", ")));
        }

        if let Some(minutes) = daily.rotation_minutes {
            text.push_str("\n[dailydrive.rotation]\n");
            text.push_str(
                "# The podcasts you follow take turns, more often the ones you hear most.\n\
                 # Minutes of them per drive, on top of the shows listed above.\n",
            );
            text.push_str(&format!("minutes = {minutes}\n"));
        }
    }

    if let Some(notify) = &answers.notify {
        text.push_str("\n[notify]\n");
        if let Some(topic) = &notify.ntfy {
            text.push_str(&format!("ntfy = {}\n", quote(topic)));
        }
        if let Some(telegram) = &notify.telegram {
            text.push_str("\n[notify.telegram]\n");
            text.push_str(&format!("bot_token = {}\n", quote(&telegram.bot_token)));
            text.push_str(&format!("chat_id = {}\n", quote(&telegram.chat_id)));
        }
    }
    text
}

/// A piece of text as a TOML string, with quotes and escapes as needed.
fn quote(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

/// What to do once the settings are saved.
pub fn next_steps(answers: &Answers) -> String {
    let mut steps = String::from("\nWhat to try next:\n");
    let mut step = |command: &str, purpose: &str| {
        steps.push_str(&format!("  {command:<36} {purpose}\n"));
    };

    if !answers.logged_in {
        step("scaletta auth login", "logs you in to Spotify");
    }
    if answers.daily_drive.is_some() {
        step(
            "scaletta dailydrive run --dry-run",
            "shows the playlist it would build",
        );
        step("scaletta dailydrive run", "builds it");
    }
    if answers.notify.is_some() {
        step("scaletta notify test", "sends a test alert");
    }
    step("scaletta --help", "lists everything else");
    steps.push_str("To run it on a schedule, see \"Run it on a server\" in the README.");
    steps
}

/// The backend that really talks to Spotify and to the alert services.
struct RealBackend {
    paths: Paths,
}

impl RealBackend {
    fn token_store(&self) -> TokenStore {
        TokenStore::new(self.paths.token_file())
    }
}

impl Backend for RealBackend {
    fn check_credentials(&mut self, spotify: &SpotifyConfig) -> Result<()> {
        // Asking for a token for the app itself succeeds only with a valid
        // client ID and secret.
        Authenticator::new(spotify).app_token(unix_now())?;
        Ok(())
    }

    fn login_days_left(&mut self) -> Option<u64> {
        let token = self.token_store().load().ok().flatten()?;
        let now = unix_now();
        let usable = now < token.login_expires_at() && token.missing_scopes(SCOPES).is_empty();
        usable.then(|| token.login_days_left(now))
    }

    fn login(&mut self, spotify: &SpotifyConfig, announce: &mut dyn FnMut(&str)) -> Result<()> {
        let auth = Authenticator::new(spotify);
        let token = login(
            &auth,
            &spotify.redirect_uri,
            SCOPES,
            LOGIN_TIMEOUT,
            |link| announce(link),
        )?;
        self.token_store().save(&token)?;
        Ok(())
    }

    fn search_shows(&mut self, spotify: &SpotifyConfig, query: &str) -> Result<Vec<Show>> {
        let mut client = session::client(spotify, &self.paths)?;
        Ok(client.search_shows(query, 5, spotify.market.as_deref())?)
    }

    fn show(&mut self, spotify: &SpotifyConfig, reference: &str) -> Result<Show> {
        let mut client = session::client(spotify, &self.paths)?;
        Ok(client.show(reference, spotify.market.as_deref())?)
    }

    fn followed_shows(&mut self, spotify: &SpotifyConfig) -> Result<Vec<Show>> {
        let mut client = session::client(spotify, &self.paths)?;
        Ok(client.followed_shows()?)
    }

    fn create_playlist(&mut self, spotify: &SpotifyConfig, name: &str) -> Result<Playlist> {
        let mut client = session::client(spotify, &self.paths)?;
        Ok(client.create_playlist(name, "Filled by scaletta's Daily Drive.", false)?)
    }

    fn send_test_alert(&mut self, notify: &NotifyConfig) -> Result<()> {
        let Some(notifier) = Notifier::new(notify.clone()) else {
            bail!("no alert service was chosen");
        };
        notifier.send(
            "scaletta: test message",
            "If you can read this, alerts from scaletta will reach you.",
        )?;
        Ok(())
    }

    fn suggest_topic(&mut self) -> Result<String> {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes)
            .map_err(|error| anyhow::anyhow!("no random numbers available: {error}"))?;
        let random: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(format!("scaletta-{random}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::Scripted;
    use scaletta_core::Config;
    use scaletta_dailydrive::DailyDriveConfig;

    const PLAYLIST_LINK: &str = "https://open.spotify.com/playlist/34nCFkIuIkiFF4W5dJKiTi";
    const NEWS: &str = "6BRSvIBNQnB68GuoXJRCnQ";
    const TALK: &str = "6z4NLXyHPga1UmSJsPK7G1";
    const HISTORY: &str = "4rOoJ6Egrf8K2IrywzwOMk";

    /// Plays Spotify and the alert services, and notes what was asked.
    #[derive(Default)]
    struct FakeBackend {
        calls: Vec<String>,
        /// Secrets that Spotify refuses.
        bad_secrets: Vec<&'static str>,
        /// Whether a login is saved before setup starts.
        days_left: Option<u64>,
        /// How many times the browser login fails before it works.
        login_failures: u32,
        /// The podcasts the user follows on Spotify.
        followed: Vec<Show>,
        /// Whether Spotify refuses to say what the user follows.
        followed_fails: bool,
        alerts_fail: bool,
    }

    impl Backend for FakeBackend {
        fn check_credentials(&mut self, spotify: &SpotifyConfig) -> Result<()> {
            self.calls.push(format!("check {}", spotify.client_id));
            if self.bad_secrets.contains(&spotify.client_secret.as_str()) {
                bail!("Invalid client secret");
            }
            Ok(())
        }

        fn login_days_left(&mut self) -> Option<u64> {
            self.days_left
        }

        fn login(&mut self, _: &SpotifyConfig, announce: &mut dyn FnMut(&str)) -> Result<()> {
            self.calls.push("login".to_string());
            announce("https://accounts.spotify.com/authorize?fake");
            if self.login_failures > 0 {
                self.login_failures -= 1;
                bail!("nothing arrived from the browser");
            }
            Ok(())
        }

        fn search_shows(&mut self, _: &SpotifyConfig, query: &str) -> Result<Vec<Show>> {
            self.calls.push(format!("search {query}"));
            Ok(match query {
                "news" => vec![show(NEWS, "NPR News Now"), show(TALK, "Other News")],
                _ => vec![],
            })
        }

        fn show(&mut self, _: &SpotifyConfig, reference: &str) -> Result<Show> {
            self.calls.push(format!("show {reference}"));
            if reference.contains(TALK) {
                Ok(show(TALK, "Freakonomics \"Radio\""))
            } else {
                bail!("Spotify answered 404: Resource not found")
            }
        }

        fn followed_shows(&mut self, _: &SpotifyConfig) -> Result<Vec<Show>> {
            self.calls.push("followed".to_string());
            if self.followed_fails {
                bail!("Spotify answered 403: Insufficient client scope");
            }
            Ok(self.followed.clone())
        }

        fn create_playlist(&mut self, _: &SpotifyConfig, name: &str) -> Result<Playlist> {
            self.calls.push(format!("create {name}"));
            Ok(Playlist {
                id: "3cEYpjA9oz9GiPac4AsH4n".to_string(),
                name: name.to_string(),
            })
        }

        fn send_test_alert(&mut self, notify: &NotifyConfig) -> Result<()> {
            self.calls.push(format!(
                "alert ntfy={} telegram={}",
                notify.ntfy.is_some(),
                notify.telegram.is_some()
            ));
            if self.alerts_fail {
                bail!("answered 404");
            }
            Ok(())
        }

        fn suggest_topic(&mut self) -> Result<String> {
            Ok("scaletta-0123456789abcdef".to_string())
        }
    }

    fn show(id: &str, name: &str) -> Show {
        Show {
            id: id.to_string(),
            name: name.to_string(),
            ..Show::default()
        }
    }

    /// Runs the conversation with the given answers against a settings file
    /// that does not exist yet.
    fn talk(backend: &mut FakeBackend, answers: &[&str]) -> (Option<Answers>, Scripted) {
        let folder = tempfile::tempdir().unwrap();
        let mut prompter = Scripted::new(answers);
        let outcome = converse(&mut prompter, backend, &folder.path().join("config.toml"));
        let answers = outcome.unwrap_or_else(|error| {
            panic!(
                "{error:#}\n--- conversation so far ---\n{}",
                prompter.shown()
            )
        });
        assert_eq!(
            prompter.unused(),
            0,
            "answers left over:\n{}",
            prompter.shown()
        );
        (answers, prompter)
    }

    /// The answers for the first two steps: credentials, no country, and no
    /// login.
    const APP_NO_LOGIN: [&str; 4] = ["my-id", "my-secret", "", "n"];

    /// Appends answers for the later steps to a first part.
    fn then(first: &[&'static str], rest: &[&'static str]) -> Vec<&'static str> {
        [first, rest].concat()
    }

    #[test]
    fn the_shortest_setup_is_credentials_and_nothing_else() {
        let mut backend = FakeBackend::default();
        // No Daily Drive, no alerts.
        let (answers, prompter) = talk(&mut backend, &then(&APP_NO_LOGIN, &["n", "n"]));
        let answers = answers.unwrap();

        assert_eq!(answers.spotify.client_id, "my-id");
        assert_eq!(answers.spotify.client_secret, "my-secret");
        assert_eq!(answers.spotify.market, None);
        assert!(!answers.logged_in);
        assert_eq!(answers.daily_drive, None);
        assert_eq!(answers.notify, None);
        assert_eq!(backend.calls, ["check my-id"]);
        // The secret was asked for as a secret.
        assert!(prompter.shown().contains("? (secret) Client secret"));
        assert!(prompter.shown().contains("They work."));
    }

    #[test]
    fn wrong_credentials_are_asked_for_again() {
        let mut backend = FakeBackend {
            bad_secrets: vec!["typo"],
            ..FakeBackend::default()
        };
        let answers = [
            "my-id", "typo", "y", // refused; enter them again
            "my-id", "right", "it", "n", "n", "n",
        ];
        let (result, prompter) = talk(&mut backend, &answers);

        let spotify = result.unwrap().spotify;
        assert_eq!(spotify.client_secret, "right");
        assert_eq!(spotify.market.as_deref(), Some("IT"));
        assert!(
            prompter
                .shown()
                .contains("Spotify did not accept them: Invalid client secret")
        );
    }

    #[test]
    fn giving_up_on_the_credentials_stops_setup() {
        let mut backend = FakeBackend {
            bad_secrets: vec!["typo"],
            ..FakeBackend::default()
        };
        let folder = tempfile::tempdir().unwrap();
        let mut prompter = Scripted::new(&["my-id", "typo", "n"]);

        let error = converse(
            &mut prompter,
            &mut backend,
            &folder.path().join("config.toml"),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("could not be checked"),
            "{error}"
        );
    }

    #[test]
    fn empty_answers_and_a_bad_country_are_asked_again() {
        let mut backend = FakeBackend::default();
        let answers = ["", "my-id", "", "my-secret", "Italy", "IT", "n", "n", "n"];
        let (result, prompter) = talk(&mut backend, &answers);

        assert_eq!(result.unwrap().spotify.market.as_deref(), Some("IT"));
        let shown = prompter.shown();
        assert!(shown.contains("The client ID cannot be empty."));
        assert!(shown.contains("The client secret cannot be empty."));
        assert!(shown.contains("not a two-letter country code"));
    }

    #[test]
    fn an_existing_file_is_only_replaced_on_a_clear_yes() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        std::fs::write(&file, "# mine\n").unwrap();

        // Enter means no.
        let mut prompter = Scripted::new(&[""]);
        let outcome = converse(&mut prompter, &mut FakeBackend::default(), &file).unwrap();
        assert_eq!(outcome, None);
        assert!(prompter.shown().contains("Nothing was changed."));

        let mut prompter = Scripted::new(&then(&["y"], &then(&APP_NO_LOGIN, &["n", "n"])));
        let outcome = converse(&mut prompter, &mut FakeBackend::default(), &file).unwrap();
        assert!(outcome.is_some());
        // The conversation itself never writes.
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# mine\n");
    }

    #[test]
    fn saving_keeps_the_old_file_as_a_backup() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        std::fs::write(&file, "# mine\n").unwrap();

        save(&file, "# new\n").unwrap();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# new\n");
        let backup = folder.path().join("config.toml.bak");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "# mine\n");
    }

    #[cfg(unix)]
    #[test]
    fn the_settings_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("nested").join("config.toml");
        save(&file, "x").unwrap();

        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn login_can_fail_and_be_tried_again() {
        let mut backend = FakeBackend {
            login_failures: 1,
            ..FakeBackend::default()
        };
        // Log in: yes. It fails; try again: yes. Then no Daily Drive, no alerts.
        let answers = ["my-id", "my-secret", "", "y", "y", "n", "n"];
        let (result, prompter) = talk(&mut backend, &answers);

        assert!(result.unwrap().logged_in);
        assert_eq!(backend.calls, ["check my-id", "login", "login"]);
        let shown = prompter.shown();
        assert!(shown.contains("https://accounts.spotify.com/authorize?fake"));
        assert!(shown.contains("ssh -L 8888:127.0.0.1:8888"));
        assert!(shown.contains("The login did not work: nothing arrived from the browser"));
        assert!(shown.contains("Logged in."));
    }

    #[test]
    fn an_existing_login_is_kept_unless_asked_otherwise() {
        let mut backend = FakeBackend {
            days_left: Some(120),
            ..FakeBackend::default()
        };
        // Enter at "Log in again anyway" keeps the login.
        let (result, prompter) = talk(&mut backend, &["my-id", "my-secret", "", "", "n", "n"]);

        assert!(result.unwrap().logged_in);
        assert!(
            prompter
                .shown()
                .contains("already logged in, for another 120 days")
        );
        assert!(!backend.calls.contains(&"login".to_string()));
    }

    #[test]
    fn daily_drive_with_a_new_playlist_searched_and_pasted_podcasts() {
        let mut backend = FakeBackend {
            days_left: Some(120),
            ..FakeBackend::default()
        };
        let answers = [
            "my-id",
            "my-secret",
            "IT",
            "",                  // app; keep the login
            "y",                 // set up Daily Drive
            "1",                 // create a new playlist
            "news",              // search
            "1",                 // NPR News Now
            "y",                 // always first
            "",                  // the newest episode
            "nothing like this", // a search with no results
            &format!("https://open.spotify.com/show/{TALK}?si=abc"),
            "n", // not pinned
            "2", // the oldest unfinished
            "news",
            "1",                 // the same show again: refused
            "",                  // done with podcasts
            "12",                // songs
            "",                  // top tracks: yes
            "indie pop, jazz ,", // genres
            "pmm",               // pattern
            "n",                 // no alerts
        ];
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert_eq!(daily.playlist, "3cEYpjA9oz9GiPac4AsH4n");
        assert_eq!(daily.songs, 12);
        assert!(daily.top_tracks);
        assert_eq!(daily.genres, ["indie pop", "jazz"]);
        assert_eq!(daily.pattern.to_string(), "PMM");
        assert_eq!(
            daily.podcasts,
            [
                PodcastAnswer {
                    show: show(NEWS, "NPR News Now"),
                    pinned: true,
                    mode: EpisodeMode::Newest,
                },
                PodcastAnswer {
                    show: show(TALK, "Freakonomics \"Radio\""),
                    pinned: false,
                    mode: EpisodeMode::OldestUnplayed,
                },
            ]
        );
        let shown = prompter.shown();
        assert!(shown.contains("Created. You will find \"Daily Drive\""));
        assert!(shown.contains("Nothing found for \"nothing like this\""));
        assert!(shown.contains("NPR News Now is already on the list."));
        assert!(backend.calls.contains(&"create Daily Drive".to_string()));
        // Logged in but following nothing: said, and then by name as usual.
        assert!(shown.contains("You do not follow any podcasts on Spotify"));
        assert!(shown.contains("Now your podcasts. For each one, type part of its name"));
    }

    /// The answers up to the podcasts for someone who is already logged in:
    /// credentials, no country, keep the login, set up Daily Drive, create
    /// the playlist.
    const LOGGED_IN_TO_PODCASTS: [&str; 6] = ["my-id", "my-secret", "", "", "y", "1"];

    /// The answers after the podcasts: default songs, top tracks, no genres,
    /// default pattern, no alerts.
    const AFTER_PODCASTS: [&str; 5] = ["", "", "", "", "n"];

    fn following(shows: Vec<Show>) -> FakeBackend {
        FakeBackend {
            days_left: Some(120),
            followed: shows,
            ..FakeBackend::default()
        }
    }

    #[test]
    fn followed_podcasts_are_listed_and_picked_by_number() {
        let mut backend = following(vec![
            show(NEWS, "NPR News Now"),
            show(TALK, "Freakonomics \"Radio\""),
            show(HISTORY, "History Hour"),
        ]);
        let picking = [
            "2",    // every one picked, every day
            "3, 1", // History Hour, then NPR News Now
            "2",    // of those two, NPR News Now plays first
            "news", // one more, by name
            "1",    // NPR News Now again: refused
            "",     // done with podcasts
        ];
        let answers = then(&LOGGED_IN_TO_PODCASTS, &then(&picking, &AFTER_PODCASTS));
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        // In the order picked, not the order listed.
        assert_eq!(
            daily.podcasts,
            [
                PodcastAnswer {
                    show: show(HISTORY, "History Hour"),
                    pinned: false,
                    mode: EpisodeMode::Newest,
                },
                PodcastAnswer {
                    show: show(NEWS, "NPR News Now"),
                    pinned: true,
                    mode: EpisodeMode::Newest,
                },
            ]
        );
        let shown = prompter.shown();
        // One question for the list, none for each show.
        assert_eq!(shown.matches("Which of them should play first").count(), 1);
        assert!(!shown.contains("Always play History Hour first"));
        assert!(shown.contains("These are the ones you follow on Spotify."));
        assert!(shown.contains("  2. Freakonomics \"Radio\""));
        assert!(shown.contains("To add a podcast that is not on that list"));
        assert!(shown.contains("NPR News Now is already on the list."));
        assert!(!shown.contains("Now your podcasts. For each one"));
        assert!(backend.calls.contains(&"followed".to_string()));
    }

    #[test]
    fn followed_podcasts_can_take_turns_with_some_in_every_drive() {
        let mut backend = following(vec![
            show(NEWS, "NPR News Now"),
            show(TALK, "Freakonomics Radio"),
            show(HISTORY, "History Hour"),
        ]);
        let picking = [
            "",    // take turns, the suggested answer
            "abc", // not a number of minutes
            "45",  // minutes per drive
            "1",   // NPR News Now in every drive
            "1",   // and first
            "",    // done with podcasts
        ];
        let answers = then(&LOGGED_IN_TO_PODCASTS, &then(&picking, &AFTER_PODCASTS));
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert_eq!(daily.rotation_minutes, Some(45));
        assert_eq!(daily.podcasts.len(), 1);
        assert!(daily.podcasts[0].pinned);
        let shown = prompter.shown();
        assert!(shown.contains("You follow 3 on Spotify."));
        assert!(shown.contains("Please type a number of minutes from 5 to 600."));
        assert!(shown.contains("Which should be in every drive?"));
    }

    #[test]
    fn taking_turns_with_no_music_still_makes_a_daily_drive() {
        let mut backend = following(vec![show(NEWS, "NPR News Now")]);
        // Take turns, 60 minutes, nothing pinned, no more; 0 songs, the
        // default pattern, no alerts.
        let picking = ["", "", "", "", "0", "", "n"];
        let answers = then(&LOGGED_IN_TO_PODCASTS, &picking);
        let (result, _) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert!(daily.podcasts.is_empty());
        assert_eq!(daily.rotation_minutes, Some(60));
        assert_eq!(daily.songs, 0);
    }

    #[test]
    fn picking_none_of_the_followed_podcasts_leaves_adding_by_link() {
        let mut backend = following(vec![show(NEWS, "NPR News Now")]);
        let link = format!("https://open.spotify.com/show/{TALK}");
        let picking = [
            "2",           // every one picked, every day
            "",            // none of the followed ones
            link.as_str(), // another one, pasted
            "",            // not pinned
            "",            // the newest episode
            "",            // done with podcasts
        ];
        let answers = [
            &LOGGED_IN_TO_PODCASTS[..],
            &picking[..],
            &AFTER_PODCASTS[..],
        ]
        .concat();
        let (result, _) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert_eq!(daily.podcasts.len(), 1);
        assert_eq!(daily.podcasts[0].show.id, TALK);
    }

    #[test]
    fn a_wrong_number_among_the_followed_podcasts_is_asked_again() {
        let mut backend = following(vec![show(NEWS, "NPR News Now"), show(HISTORY, "History")]);
        // 3 is not on the list; "all" then takes both; none plays first.
        let picking = ["2", "1, 3", "all", "", ""];
        let answers = then(&LOGGED_IN_TO_PODCASTS, &then(&picking, &AFTER_PODCASTS));
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert!(
            prompter
                .shown()
                .contains("\"3\" is not a number from 1 to 2.")
        );
        let names: Vec<&str> = daily
            .podcasts
            .iter()
            .map(|podcast| podcast.show.name.as_str())
            .collect();
        assert_eq!(names, ["NPR News Now", "History"]);
    }

    #[test]
    fn when_the_followed_podcasts_cannot_be_read_setup_goes_on_by_name() {
        let mut backend = FakeBackend {
            followed_fails: true,
            ..following(vec![show(NEWS, "NPR News Now")])
        };
        // Search, take the second result, defaults, done.
        let picking = ["news", "2", "", "", ""];
        let answers = then(&LOGGED_IN_TO_PODCASTS, &then(&picking, &AFTER_PODCASTS));
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert_eq!(daily.podcasts.len(), 1);
        assert_eq!(daily.podcasts[0].show.name, "Other News");
        let shown = prompter.shown();
        assert!(shown.contains(
            "The podcasts you follow could not be looked up: \
             Spotify answered 403: Insufficient client scope"
        ));
        assert!(shown.contains("Now your podcasts. For each one, type part of its name"));
        assert!(!shown.contains("These are the ones you follow"));
    }

    #[test]
    fn without_a_login_the_playlist_is_pasted_and_episodes_are_the_newest() {
        let mut backend = FakeBackend::default();
        let answers = then(
            &APP_NO_LOGIN,
            &[
                "y",                 // set up Daily Drive
                "not a link at all", // refused
                PLAYLIST_LINK,
                "news",
                "3", // none of these
                "news",
                "2", // Other News
                "",  // not pinned; no question about which episode
                "",  // done
                "",  // 19 songs
                "",  // top tracks
                "",  // no genres
                "",  // default pattern
                "n", // no alerts
            ],
        );
        let (result, prompter) = talk(&mut backend, &answers);
        let daily = result.unwrap().daily_drive.unwrap();

        assert_eq!(daily.playlist, PLAYLIST_LINK);
        assert_eq!(daily.podcasts.len(), 1);
        assert_eq!(daily.podcasts[0].show.name, "Other News");
        assert_eq!(daily.podcasts[0].mode, EpisodeMode::Newest);
        assert_eq!(daily.songs, 19);
        assert_eq!(daily.pattern.to_string(), "PMMMM");
        assert!(!prompter.shown().contains("Which episode of it?"));
        assert!(!backend.calls.iter().any(|call| call.starts_with("create")));
        // Spotify would not say what an anonymous visitor follows.
        assert!(!backend.calls.contains(&"followed".to_string()));
    }

    #[test]
    fn a_daily_drive_with_nothing_in_it_is_left_out() {
        let mut backend = FakeBackend::default();
        // A playlist, no podcasts, songs but no source for them.
        let answers = then(&APP_NO_LOGIN, &["y", PLAYLIST_LINK, "", "", "n", "", "n"]);
        let (result, prompter) = talk(&mut backend, &answers);

        assert_eq!(result.unwrap().daily_drive, None);
        assert!(
            prompter
                .shown()
                .contains("That leaves nothing to put in the playlist")
        );
    }

    #[test]
    fn alerts_through_both_services_with_a_test_message() {
        let mut backend = FakeBackend::default();
        let answers = then(
            &APP_NO_LOGIN,
            &[
                "n", // no Daily Drive
                "y", // alerts
                "3", // both
                "",  // accept the suggested topic
                "",  // empty token: asked again
                "123:token",
                "777",
                "", // send a test message
            ],
        );
        let (result, prompter) = talk(&mut backend, &answers);
        let notify = result.unwrap().notify.unwrap();

        assert_eq!(
            notify.ntfy.as_deref(),
            Some("https://ntfy.sh/scaletta-0123456789abcdef")
        );
        let telegram = notify.telegram.unwrap();
        assert_eq!(telegram.bot_token, "123:token");
        assert_eq!(telegram.chat_id, "777");
        assert!(
            backend
                .calls
                .contains(&"alert ntfy=true telegram=true".to_string())
        );
        assert!(prompter.shown().contains("? (secret) Bot token"));
        assert!(prompter.shown().contains("Sent. Check that it arrived."));
    }

    #[test]
    fn a_failed_test_message_does_not_lose_the_alert_settings() {
        let mut backend = FakeBackend {
            alerts_fail: true,
            ..FakeBackend::default()
        };
        let answers = then(
            &APP_NO_LOGIN,
            &[
                "n",
                "y",
                "1",
                "ftp://nope",
                "https://ntfy.example/mine",
                "y",
            ],
        );
        let (result, prompter) = talk(&mut backend, &answers);

        let notify = result.unwrap().notify.unwrap();
        assert_eq!(notify.ntfy.as_deref(), Some("https://ntfy.example/mine"));
        assert_eq!(notify.telegram, None);
        let shown = prompter.shown();
        assert!(shown.contains("The address has to start with https://"));
        assert!(shown.contains("It could not be sent: answered 404"));
        assert!(shown.contains("scaletta notify test"));
    }

    #[test]
    fn typed_text_is_looked_up_directly_only_when_it_names_a_show() {
        assert!(is_direct_reference(
            "https://open.spotify.com/show/6z4NLXyHPga1UmSJsPK7G1"
        ));
        assert!(is_direct_reference("spotify:show:6z4NLXyHPga1UmSJsPK7G1"));
        assert!(is_direct_reference("6z4NLXyHPga1UmSJsPK7G1"));
        assert!(!is_direct_reference("freakonomics"));
        assert!(!is_direct_reference("the daily"));
    }

    fn full_answers() -> Answers {
        Answers {
            spotify: SpotifyConfig {
                client_id: "my-id".to_string(),
                client_secret: "se\"cr\\et".to_string(),
                redirect_uri: DEFAULT_REDIRECT_URI.to_string(),
                market: Some("IT".to_string()),
            },
            daily_drive: Some(DailyDriveAnswers {
                playlist: PLAYLIST_LINK.to_string(),
                podcasts: vec![
                    PodcastAnswer {
                        show: show(NEWS, "NPR News Now"),
                        pinned: true,
                        mode: EpisodeMode::Newest,
                    },
                    PodcastAnswer {
                        show: show(TALK, "Freakonomics \"Radio\" — è così"),
                        pinned: false,
                        mode: EpisodeMode::OldestUnplayed,
                    },
                ],
                rotation_minutes: Some(45),
                songs: 12,
                top_tracks: true,
                genres: vec!["indie pop".to_string(), "r&b \"soul\"".to_string()],
                pattern: "PMM".parse().unwrap(),
            }),
            notify: Some(NotifyConfig {
                ntfy: Some("https://ntfy.sh/scaletta-0123".to_string()),
                telegram: Some(TelegramConfig {
                    bot_token: "123:token".to_string(),
                    chat_id: "777".to_string(),
                }),
            }),
            logged_in: true,
        }
    }

    /// The file setup writes has to be one scaletta itself can read back,
    /// with every value intact, awkward characters included.
    #[test]
    fn the_written_file_reads_back_as_the_same_settings() {
        let answers = full_answers();
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(folder.path());
        save(&paths.config_file(), &render(&answers, 1_796_756_651)).unwrap();

        let config = Config::load(&paths).unwrap();
        assert_eq!(config.spotify, answers.spotify);

        let daily = DailyDriveConfig::from_config(&config).unwrap();
        assert_eq!(daily.playlist, PLAYLIST_LINK);
        assert_eq!(daily.pattern.to_string(), "PMM");
        assert_eq!(daily.songs, 12);
        assert_eq!(daily.music.top_tracks, 30);
        assert_eq!(daily.music.genres, ["indie pop", "r&b \"soul\""]);
        assert_eq!(daily.rotation.map(|rotation| rotation.minutes), Some(45));
        assert_eq!(daily.podcasts.len(), 2);
        assert_eq!(daily.podcasts[0].name.as_deref(), Some("NPR News Now"));
        assert!(daily.podcasts[0].pinned);
        assert_eq!(daily.podcasts[0].mode, EpisodeMode::Newest);
        assert_eq!(
            daily.podcasts[1].name.as_deref(),
            Some("Freakonomics \"Radio\" — è così")
        );
        assert_eq!(daily.podcasts[1].mode, EpisodeMode::OldestUnplayed);
        assert!(daily.podcasts[1].show.ends_with(TALK));

        let notify: NotifyConfig = scaletta_core::load_section(&paths, "notify")
            .unwrap()
            .unwrap();
        assert_eq!(Some(notify), answers.notify);
    }

    #[test]
    fn the_smallest_file_reads_back_too() {
        let answers = Answers {
            daily_drive: None,
            notify: None,
            logged_in: false,
            spotify: SpotifyConfig {
                market: None,
                ..full_answers().spotify
            },
        };
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(folder.path());
        let text = render(&answers, 0);
        save(&paths.config_file(), &text).unwrap();

        assert_eq!(Config::load(&paths).unwrap().spotify, answers.spotify);
        assert!(!text.contains("[dailydrive]") && !text.contains("[notify]"));
        assert!(text.contains("written by `scaletta setup` on 1970-01-01 00:00 UTC"));
    }

    #[test]
    fn switched_off_top_tracks_are_written_as_zero() {
        let mut answers = full_answers();
        let daily = answers.daily_drive.as_mut().unwrap();
        daily.top_tracks = false;
        daily.genres.clear();
        daily.songs = 0;

        let text = render(&answers, 0);
        assert!(text.contains("top_tracks = 0\n"), "{text}");
        assert!(!text.contains("genres ="), "{text}");
    }

    #[test]
    fn next_steps_fit_what_was_set_up() {
        let all = next_steps(&full_answers());
        assert!(all.contains("scaletta dailydrive run --dry-run"));
        assert!(all.contains("scaletta notify test"));
        assert!(!all.contains("scaletta auth login"));

        let bare = next_steps(&Answers {
            daily_drive: None,
            notify: None,
            logged_in: false,
            ..full_answers()
        });
        assert!(bare.contains("scaletta auth login"));
        assert!(!bare.contains("dailydrive") && !bare.contains("notify test"));
    }
}
