# scaletta

A companion toolkit for Spotify, written in Rust. Daily Drive (a playlist that mixes
podcast episodes with music) is the first feature. More will follow, each as its own
crate and its own subcommand.

## Layout

- `crates/scaletta`: the `scaletta` binary. It parses the command line and prints
  results; it holds no logic of its own.
- `crates/scaletta-core`: shared by every feature. The data model today; Spotify login
  and API client later.
- `crates/scaletta-dailydrive`: Daily Drive decisions. Pure code: no network, no files.

A new feature gets a `crates/scaletta-<feature>` crate and a subcommand in the binary.

## Commands

```bash
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all
```

All four must pass before committing.

## Git and pull requests

- The default branch is `master`. There is no `main`.
- Name branches plainly, for example `spotify-client`. Never use a `claude/` prefix.
- Open pull requests against `master`. The maintainer reviews and merges them; never
  merge a pull request or push to `master` yourself.
- This repository is public. Never commit credentials, tokens, local config or run
  state. `.gitignore` covers the usual files; check `git status` before committing.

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
- Search returns at most 10 results per request.
- Redirect URIs must be `http://127.0.0.1:<port>/...` or HTTPS. `localhost` is refused.
- Refresh tokens expire 180 days after the user logged in. A refresh may also return a
  new refresh token, which replaces the old one.
- A developer app needs a Premium account and is limited to 5 authorized users.
