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
| Spotify login and API client | Next |
| Daily Drive building a real playlist | Planned |
| Running on a schedule | Planned |

## Requirements

- [Rust](https://rustup.rs) 1.85 or newer.
- For the Spotify features, once they land: a Spotify Premium account and a Spotify
  developer app. Spotify requires Premium for developer apps.

## Try it

Nothing talks to Spotify yet, but you can see how a mix pattern lays out a playlist
using placeholder items. In a pattern, `P` is a podcast episode and `M` is a song; the
pattern repeats until the items run out.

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

## Layout

The repository is a Cargo workspace.

| Crate | What it is |
|---|---|
| `crates/scaletta` | The `scaletta` command-line program. One subcommand per feature. |
| `crates/scaletta-core` | Shared pieces: the data model today, Spotify login and API client later. |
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

The default branch is `master`. Changes arrive as pull requests from plainly named
branches, for example `spotify-client`.

## Credits

The Daily Drive feature re-implements the idea behind
[patdeg/dailydrive](https://github.com/patdeg/dailydrive) (MIT).

## License

[MIT](LICENSE)
