# scaletta

A companion toolkit for Spotify, written in Rust. Daily Drive (a playlist that mixes
podcast episodes with music) is the first feature. More will follow, each as its own
crate and its own subcommand.

## Layout

- `crates/scaletta`: the `scaletta` binary. It parses the command line and prints
  results; it holds no logic of its own.
- `crates/scaletta-core`: shared by every feature. Data model, configuration, token
  storage, the browser login and the Spotify API client (`SpotifyClient`).
- `crates/scaletta-dailydrive`: Daily Drive. Reads its `[dailydrive]` settings, asks
  Spotify for episodes and songs through the `Source` trait, and returns a `Plan`. It
  never writes to Spotify: the binary takes the plan and updates the playlist. The one
  file it owns is `dailydrive-state.json` (what the last run wrote), which a podcast
  refresh builds on. The podcast rotation (`rotation.rs`) keeps what it has learned
  about each followed show in the same file. Tests use a stand-in `Source`, so they need no HTTP.

- `crates/scaletta-history`: listening history. An SQLite file (`history.db`) holding
  one row per play, and the queries behind the statistics. SQLite is compiled in
  (`rusqlite` with `bundled`), so nothing needs installing. Its date arithmetic is in
  `time.rs`; there is no date library in the workspace.

- `crates/scaletta-playlists`: small playlist builders, one module each. `rediscover`
  picks all-time favourites that are no longer played; `capsule` saves a month's top
  tracks to a playlist of its own and records which playlist belongs to which month.
  Like Daily Drive, the crate only decides; the binary fetches and writes.

- `crates/scaletta-update`: `scaletta update`. Asks GitHub's API for the newest
  release, checks the download against its `.sha256`, makes sure the new program
  reports the expected version, and renames it over the running one. It depends on the
  asset names `release.yml` gives (`scaletta-linux-<arch>.tar.gz`): change both
  together. It also holds the rules for the once-a-day "new version" line, which the
  binary shows only on a terminal.

`scaletta setup` (`setup_cmd.rs`) is a conversation that ends in a `config.toml`. It
talks to a `Prompter` for the questions and a `Backend` for Spotify and the alert
services, so its tests script both sides. A setting that setup should ask about needs
adding in three places: the conversation, `render`, and the test that reads the
written file back.

A new feature gets a `crates/scaletta-<feature>` crate and a subcommand in the binary.
A feature small enough to be one module can join `scaletta-playlists` instead.
Its settings go in its own table of `config.toml`, read with `Config::section`, so the
core crate does not need to know about it.

## Commands

```bash
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all
```

All four must pass before committing. GitHub runs the last three on every pull request
(`.github/workflows/ci.yml`), except one that only changes documentation. To save
Actions minutes, CI does not run again on `master` after a merge.

`.github/workflows/release.yml` builds the downloadable programs and publishes them.
It runs when a change to the program reaches `master`. If the `version` in the root
`Cargo.toml` has no release yet, it releases that. Otherwise it raises the version
(patch by default, or by the `release: minor`, `release: major` or `release: none` label on
the merged pull requests), commits "Release <version>" to `master` itself and releases
that. The rules are in `.github/scripts/release-plan.sh`, which can be run locally. Its build
job also runs on pull requests that change the workflow file or `Cargo.lock`, because a new
dependency is what usually breaks a build on one of the release machines. In both
workflows, actions are pinned to a commit ID with the version in a comment; keep it
that way when updating them.

`cargo test` uses a local fake of Spotify (`mockito`) and needs no network. Checks
against the real Spotify live in `crates/scaletta-core/tests/live.rs` and are skipped
unless asked for:

```bash
cargo test -p scaletta-core --test live -- --ignored
```

Run them after changing `client.rs` or `auth.rs`. They need app credentials but no
user login.

## Configuration and credentials

- Files live in one folder: `$SCALETTA_DIR` if set, otherwise the per-user
  configuration folder (`~/.config/scaletta` on Linux). `config.toml` holds the app's
  client ID and secret; `token.json` holds the user's login.
- `SCALETTA_CLIENT_ID` and `SCALETTA_CLIENT_SECRET` override the file.
- The app identifies itself to `accounts.spotify.com` with an `Authorization: Basic`
  header. Keep it that way: in Claude Code cloud sessions on the `scaletta`
  environment, the network proxy replaces that header with the real credentials. There,
  set both variables to the placeholder `proxy-injected` and use a scratch folder for
  `SCALETTA_DIR`.
- The browser login cannot complete in a cloud session, because Spotify redirects to
  `127.0.0.1` on the machine running the browser. Only calls that need no user (shows,
  search, public playlists) can be made live from there. Anything needing a user token
  is covered by tests against the fake.
- `scaletta dailydrive run --dry-run` works live without a user when the settings use
  `top_tracks = 0` and take music from a public playlist or from genres.
- The login asks for `SCOPES` (in `auth.rs`), which is deliberately more than the
  features use (`USED_SCOPES`), so that a new feature does not make every user log in
  again. A feature that starts using a scope adds it to `USED_SCOPES`. If it needs one
  that is not in `SCOPES` at all, adding it means a new login for everyone: say so in the
  pull request. Either way, check `has_permission` first and leave the part out with a
  note when it is missing, rather than failing the run.
- A command that changes something on Spotify must have a `--dry-run`, and must stop
  without writing when any lookup fails.
- Alerts (`[notify]`, `scaletta_core::Notifier`) go to ntfy and Telegram, which are not
  on the cloud environment's allowed hosts. They are tested against a local fake only.
  Error text ends up in alerts, so no error message may ever contain a secret.

## Git and pull requests

- The default branch is `master`. There is no `main`.
- Name branches plainly, for example `spotify-client`. Never use a `claude/` prefix.
- Open pull requests against `master`. The maintainer reviews and merges them; never
  merge a pull request or push to `master` yourself.
- This repository is public. Never commit credentials, tokens, local config or run
  state. `.gitignore` covers the usual files; check `git status` before committing.
- For the same reason, never put a link to a Claude session (`claude.ai/code/session_...`)
  in a commit message, a pull request or a comment. That includes the `Claude-Session:`
  trailer: leave it out.

## Code style

- Favour plain, explicit code over clever abstractions. When a Rust idiom is not
  obvious, explain it in the pull request description; comparisons with C or C++ are
  welcome.
- Blocking I/O only. No async runtime until a feature needs one.
- `unsafe` is forbidden for the whole workspace.
- Library crates return typed errors made with `thiserror`. Only the binary uses
  `anyhow`.
- Keep logic in the library crates, with unit tests next to the code. Tests must pass
  without Spotify credentials and without network access.
- Dependency versions live in the root `Cargo.toml` under `[workspace.dependencies]`.

## Spotify API facts

Checked against Spotify's developer documentation in December 2026. Re-check before
relying on them, because Spotify changed its API several times in 2026.

- Playlist contents are read and written through `/v1/playlists/{id}/items` (GET, PUT,
  POST), at most 100 items per request. The older `/tracks` path was removed.
- Search returns at most 10 results per request; asking for more is an error
  (`Invalid limit`).
- Reading a playlist accepts a `fields` filter, which shrinks a full page from about
  150 KB to about 6 KB. With it, episodes come back with `artists: [{"name": null}]`.
- A token for the app alone (client credentials) can read shows, search and public
  playlists. Top tracks and writing playlists need a user login.
- With a user login, Spotify uses the country of the account and ignores the `market`
  parameter. The `market` setting matters only for calls made without a login.
- The podcasts a user follows are read from `/v1/me/shows`, at most 50 per request,
  with the `user-library-read` permission. The reference calls them "saved shows" and
  does not say that following a podcast in the app is what saves it; scaletta assumes
  so, and this has not been checked against a real account.
- There is no way to read the app's Home screen or any suggested podcasts. Nothing in
  the API recommends shows: top items are artists and tracks only, recently played
  leaves episodes out, and the recommendation and browse endpoints return tracks and
  playlists and are deprecated or removed.
- Episodes carry `resume_point.fully_played` only for a logged-in user who granted
  `user-read-playback-position`. Without it the field is absent, which must not be
  read as "unfinished": the client reports through `knows_finished_episodes` whether
  the flag can be trusted.
- Episodes also carry `resume_point.resume_position_ms` (how far the user got),
  `duration_ms` and `release_date` (`2026-12-08`, or only the month or year). Users
  report that `fully_played` read from a show's episode list does not always match
  the app, so the rotation counts an episode as heard from 80% of its length too.
  Shows carry `publisher` and `languages`. Nothing in the API lists similar shows;
  the rotation's discovery is a search by publisher and topic.
- Recently played (`/v1/me/player/recently-played`, last 50 tracks, no episodes)
  gives each play's `context.uri`, such as `spotify:playlist:<id>`; Daily Drive uses
  it to see how far into its playlist the user got. One episode with its resume point
  is read from `/v1/episodes/{id}`.
- Tracks carry `external_ids.isrc`, the code of the recording. The reference marks
  `external_ids` as deprecated, so nothing may depend on it being there; duplicate
  detection falls back to title and artists.
- Redirect URIs must be `http://127.0.0.1:<port>/...` or HTTPS. `localhost` is refused.
- Refresh tokens expire 180 days after the user logged in. A refresh may also return a
  new refresh token, which replaces the old one.
- A developer app needs a Premium account and is limited to 5 authorized users.
