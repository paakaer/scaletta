# scaletta

A companion toolkit for Spotify, written in Rust. *Scaletta* is Italian for a setlist.

It adds things Spotify itself does not offer, as subcommands of one program. The first
is **Daily Drive**: a playlist that mixes the latest episodes of your podcasts with
music you like, refreshed automatically. Spotify removed its own Daily Drive in March
2026.

This is an independent project and is not affiliated with Spotify.

## Status

Early days.

| Piece | State |
|---|---|
| Daily Drive mixing logic (order of episodes and songs) | Done |
| Spotify login and API client | Done |
| Daily Drive building a real playlist | Done |
| Refreshing only the podcasts between full runs | Done |
| Running on a schedule | Documented for cron |

## Requirements

- [Rust](https://rustup.rs) 1.85 or newer.
- For anything that talks to Spotify: a Spotify Premium account and a Spotify
  developer app. Spotify requires Premium for developer apps.

## Try it without Spotify

You can see how a mix pattern lays out a playlist using placeholder items. In a
pattern, `P` is a podcast episode and `M` is a song; the pattern repeats until the
items run out.

```bash
cargo run -- dailydrive preview --pattern PMMM --episodes 3 --tracks 9
```

```text
Pattern PMMM: 13 items
  1. podcast  [Pinned show 1] Latest episode
  2. podcast  [Show 1] Latest episode
  3. music    Song 1 — Artist
  4. music    Song 2 — Artist
  5. music    Song 3 — Artist
  6. podcast  [Show 2] Latest episode
  ...
```

Every command explains itself with `--help`:

```bash
cargo run -- dailydrive preview --help
```

## Connect it to Spotify

### 1. Create a Spotify developer app

On the [Spotify developer dashboard](https://developer.spotify.com/dashboard), create
an app:

- **Redirect URI**: `http://127.0.0.1:8888/callback`. Type it exactly; Spotify refuses
  `localhost`.
- **APIs used**: Web API.

The app's settings page shows the **Client ID** and, behind "View client secret", the
**Client secret**.

### 2. Tell scaletta about the app

Copy [`config.example.toml`](config.example.toml) to your configuration folder as
`config.toml` and put the two values in:

| System | File |
|---|---|
| Linux | `~/.config/scaletta/config.toml` |
| macOS | `~/Library/Application Support/scaletta/config.toml` |
| Windows | `%APPDATA%\scaletta\config.toml` |

To keep the files elsewhere, set `SCALETTA_DIR` to a folder of your choice. The two
values can also come from the environment variables `SCALETTA_CLIENT_ID` and
`SCALETTA_CLIENT_SECRET`.

### 3. Log in

```bash
cargo run -- auth login
```

This prints a link. Open it in a browser **on the same computer**, approve the request,
and the terminal reports that you are logged in. The login is saved next to
`config.toml` as `token.json`, readable only by you.

Spotify ends every login after 180 days, so this has to be repeated twice a year.
Check how long is left with:

```bash
cargo run -- auth status
```

### 4. Look around

These commands only read. A show or playlist can be given as its ID, its share link or
its URI.

```bash
cargo run -- spotify episodes https://open.spotify.com/show/6BRSvIBNQnB68GuoXJRCnQ
```

```bash
cargo run -- spotify search 'genre:"indie pop"' --limit 5
```

```bash
cargo run -- spotify top-tracks --range medium --count 10
```

```bash
cargo run -- spotify playlist <playlist link>
```

`top-tracks` needs the login. The others also work without one, using only the app's
own credentials.

## Daily Drive

Daily Drive fills one of your playlists with the newest episodes of your podcasts,
mixed with music.

### 1. Set it up

Create an empty playlist in Spotify. Then add a `[dailydrive]` section to your
`config.toml`; [`config.example.toml`](config.example.toml) has a commented template.
The shortest useful one:

```toml
[dailydrive]
playlist = "https://open.spotify.com/playlist/your-playlist-id"

[[dailydrive.podcasts]]
show = "https://open.spotify.com/show/6BRSvIBNQnB68GuoXJRCnQ"
pinned = true

[[dailydrive.podcasts]]
show = "https://open.spotify.com/show/6z4NLXyHPga1UmSJsPK7G1"
```

With only that, the music is 19 of your 30 most played tracks of the last few weeks,
one episode per show, in the pattern `PMMMM`.

| Setting | What it does | Default |
|---|---|---|
| `playlist` | The playlist to fill. **Its contents are replaced on every run.** | required |
| `pattern` | Order of podcast (`P`) and music (`M`) slots. | `PMMMM` |
| `songs` | How many songs. | `19` |
| `shuffle` | Pick songs at random. | `true` |
| `podcasts`: `show` | A show to take episodes from. | |
| `podcasts`: `episodes` | How many of its newest episodes. | `1` |
| `podcasts`: `pinned` | Put it at the top, before the pattern starts. | `false` |
| `podcasts`: `name` | What to call the show. | looked up |
| `music.top_tracks` | How many of your most played tracks to choose from; `0` is off. | `30` |
| `music.top_tracks_range` | `short`, `medium` or `long`. | `short` |
| `music.playlists` | Playlists to take songs from. | none |
| `music.genres` | Genres to discover music from. | none |

Your top tracks and playlists are music you know; genres bring in music you may not.
When genres are set, about half the songs come from each side, and no song appears
twice.

### 2. Look before it writes

```bash
cargo run -- dailydrive run --dry-run
```

This prints the playlist it would build and changes nothing.

### 3. Run it

```bash
cargo run -- dailydrive run
```

This replaces the playlist's contents. If any lookup fails, the run stops and the
playlist is left as it was.

### 4. Keep the podcasts fresh

Some shows publish many times a day. To bring in newer episodes without changing the
music:

```bash
cargo run -- dailydrive run --podcasts-only
```

This keeps the songs chosen by the last full run. When the shows have nothing newer
than what the playlist already holds, it changes nothing, so it is safe to run often.
Before any full run has happened it behaves like a full run.

scaletta remembers what the last run wrote in `dailydrive-state.json`, next to
`config.toml`. A podcast refresh reuses the saved songs as they are, so after changing
settings such as `songs` or the music sources, do a full run to apply them.

### 5. Run it on a schedule

Install the program so it can run without `cargo`. This puts `scaletta` in
`~/.cargo/bin`:

```bash
cargo install --locked --path crates/scaletta
```

On Linux or macOS, `crontab -e` opens your schedule. These two lines choose new songs
every morning at 04:00 and look for newer episodes at five past every hour, in the
computer's own time zone:

```text
0 4 * * * $HOME/.cargo/bin/scaletta dailydrive run >> $HOME/scaletta.log 2>&1
5 * * * * $HOME/.cargo/bin/scaletta dailydrive run --podcasts-only >> $HOME/scaletta.log 2>&1
```

Things to know:

- The computer has to be on at those times.
- Keep the two jobs on different minutes, as above, so they never run at once.
- Spotify ends the login after 180 days. From then on the log shows
  `the Spotify login has expired`; run `scaletta auth login` again. `scaletta auth status`
  tells you ahead of time.
- After updating the code, run the `cargo install` line again.

### If something fails

| Message | What to do |
|---|---|
| `no Spotify client ID` | Create `config.toml` as in step 2. The message names the exact path. |
| `not logged in to Spotify` | Run `scaletta auth login`. |
| `the Spotify login has expired or was revoked` | Run `scaletta auth login` again. |
| `Daily Drive is not set up yet` | Add a `[dailydrive]` section to `config.toml`. |
| `Spotify answered 403: User not registered in the Developer Dashboard` | On the app's settings page, add your Spotify account under User Management. |
| The browser shows `INVALID_CLIENT: Invalid redirect URI` | The redirect URI in the dashboard and in `config.toml` must be identical. |

## Layout

The repository is a Cargo workspace.

| Crate | What it is |
|---|---|
| `crates/scaletta` | The `scaletta` command-line program. One subcommand per feature. |
| `crates/scaletta-core` | Shared pieces: data model, configuration, Spotify login and API client. |
| `crates/scaletta-dailydrive` | Daily Drive: the podcast-and-music playlist. |

## Development

```bash
cargo build
```

```bash
cargo test
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo fmt --all
```

`cargo test` needs neither network nor credentials: Spotify is replaced by a local
fake. A few extra checks run against the real Spotify and are skipped by default. They
need the app credentials from step 2, but no login:

```bash
cargo test -p scaletta-core --test live -- --ignored
```

The default branch is `master`. Changes arrive as pull requests from plainly named
branches, for example `spotify-client`.

## Credits

The Daily Drive feature re-implements the idea behind
[patdeg/dailydrive](https://github.com/patdeg/dailydrive) (MIT).

## License

[MIT](LICENSE)
