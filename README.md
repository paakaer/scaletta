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
| Daily Drive building a real playlist | Next |
| Running on a schedule | Planned |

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

### If something fails

| Message | What to do |
|---|---|
| `no Spotify client ID` | Create `config.toml` as in step 2. The message names the exact path. |
| `not logged in to Spotify` | Run `scaletta auth login`. |
| `the Spotify login has expired or was revoked` | Run `scaletta auth login` again. |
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
