# scaletta

A companion toolkit for Spotify, written in Rust. *Scaletta* is Italian for a setlist.

This is an independent project and is not affiliated with Spotify.

## Status

Early days. What works today:

- **Daily Drive mixing logic**: decides the order of a playlist that mixes podcast
  episodes with songs, following a pattern such as `PMMMM` (one episode, four songs,
  repeat). It does not talk to Spotify yet; you can try it with placeholder items:

  ```bash
  cargo run -- dailydrive preview --pattern PMMM --episodes 3 --tracks 9
  ```

Next: Spotify login and API client, then building the real playlist.

## Layout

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
cargo clippy --all-targets
```

```bash
cargo fmt --all
```

## Credits

The Daily Drive feature re-implements the idea behind
[patdeg/dailydrive](https://github.com/patdeg/dailydrive) (MIT), which brought back
Spotify's discontinued Daily Drive playlist.

## License

[MIT](LICENSE)
