# scaletta

A companion toolkit for Spotify, written in Rust. *Scaletta* is Italian for a setlist.

It adds things Spotify itself does not offer, as subcommands of one small program that
you run by hand or on a schedule.

This is an independent project and is not affiliated with Spotify.

## What it does

- **Daily Drive.** Fills one of your playlists with the newest episodes of your
  podcasts, mixed with music you like. Spotify removed its own Daily Drive in March
  2026; this brings it back, with you choosing the shows, the music and the order.
  - A full run chooses new songs and the newest episodes.
  - A podcast refresh keeps the songs and only brings in newer episodes. It does
    nothing when there are none, so it can run every hour.
  - A dry run shows what would happen and changes nothing.
- **Listening history.** Spotify shows only the last 50 tracks you played. scaletta
  records them on a schedule and keeps them all, so you can ask for your top tracks and
  artists of any month or year, whenever you like.
- **Rediscover.** A playlist of all-time favourites you have stopped playing.
- **Time capsule.** Each month's most played tracks, saved to a playlist of their own,
  so that a year from now you can hear what that month sounded like.
- **Alerts.** A message on your phone when a scheduled run fails or the login is about
  to expire, so a problem on a server does not go unnoticed.
- **Lookups.** List a show's episodes, search for tracks, see your most played tracks,
  list a playlist. Useful for finding IDs and checking that the login works.

More is planned; see [Roadmap](#roadmap).

## Contents

1. [Install](#install)
2. [Quick start](#quick-start)
3. [Connect it to Spotify](#connect-it-to-spotify)
4. [Daily Drive](#daily-drive)
5. [Listening history](#listening-history)
6. [Rediscover](#rediscover)
7. [Time capsule](#time-capsule)
8. [Run it on a server](#run-it-on-a-server)
9. [Alerts](#alerts)
10. [Commands](#commands)
11. [Where things are kept](#where-things-are-kept)
12. [If something fails](#if-something-fails)
13. [Roadmap](#roadmap)
14. [Development](#development)

## Install

You need a Spotify Premium account. Spotify requires Premium for the developer app
that scaletta acts as.

### Download a release

The [releases page](https://github.com/paakaer/scaletta/releases) has ready-made
programs for Linux. Pick the file for your machine:

| Machine | File |
|---|---|
| ARM, 64-bit (many cloud servers, Raspberry Pi 4 and newer) | `scaletta-linux-arm64.tar.gz` |
| Intel or AMD, 64-bit | `scaletta-linux-x86_64.tar.gz` |

They are built on Ubuntu 22.04 and run on that or anything newer. There are no
downloads for macOS or Windows yet; there, [build it yourself](#or-build-it-yourself).

To install the latest one on an ARM server:

```bash
curl -L https://github.com/paakaer/scaletta/releases/latest/download/scaletta-linux-arm64.tar.gz | tar -xz
```

```bash
sudo install scaletta /usr/local/bin/
```

```bash
scaletta --version
```

### Or build it yourself

You need [Rust](https://rustup.rs) 1.85 or newer and a C compiler (on Ubuntu:
`sudo apt install build-essential`). Building is tested on Linux only; it is written
to work on macOS and Windows too, but nobody has tried yet.

```bash
git clone https://github.com/paakaer/scaletta.git
```

```bash
cd scaletta && cargo install --locked --path crates/scaletta
```

This puts `scaletta` in `~/.cargo/bin`. After updating the code, run the
`cargo install` line again.

Inside a checkout you can also run it without installing: `cargo run -- <arguments>`
does the same as `scaletta <arguments>`.

### Update

```bash
scaletta update
```

It looks for the newest release on GitHub, shows what changed and asks before
installing. The download is checked against its published checksum, and the new
program has to start and report the right version before it replaces the old one, so
a failed or broken download leaves your scaletta as it was. If scaletta is in
`/usr/local/bin`, run it as `sudo scaletta update`.

`scaletta update --check` only says whether there is a newer version.
`scaletta update --yes` installs without asking, for when nobody is at the keyboard.

When you use scaletta in a terminal, it looks for a new version once a day and says
so after the command's own output. Scheduled runs never see this line. To turn it
off, put this in `config.toml`:

```toml
[update]
check = false
```

Your settings, login and history are kept apart from the program, in
[scaletta's folder](#where-things-are-kept), so an update leaves them alone.

Version 0.2.0 has no `update` command yet; to get past it, run the `curl` and
`sudo install` lines above once more. If you built scaletta yourself, `scaletta update`
tells you to update it the same way instead:

```bash
cd scaletta && git pull && cargo install --locked --path crates/scaletta
```

`scaletta --version` shows which version you have. The
[releases page](https://github.com/paakaer/scaletta/releases) says what changed.

### Uninstall

1. Remove the lines for scaletta from your schedule (`crontab -e`), if you added any.
2. Remove the program: `sudo rm /usr/local/bin/scaletta` for a downloaded release, or
   `cargo uninstall scaletta` if you built it.
3. Remove [scaletta's folder](#where-things-are-kept), which holds your settings, the
   login and the listening history. Copy `history.db` first if you want to keep it.
4. Optionally, on your Spotify account page under
   [Manage apps](https://www.spotify.com/account/apps/), remove the app's access, and
   delete the app on the [developer dashboard](https://developer.spotify.com/dashboard).

The playlists scaletta filled stay in Spotify as they are.

## Quick start

```bash
scaletta setup
```

Setup asks a few questions and writes the settings file for you. It:

1. asks for your Spotify app's client ID and secret, and checks them with Spotify;
2. logs you in through the browser;
3. sets up Daily Drive: it can create the playlist, lets the podcasts you follow on
   Spotify [take turns](#let-the-podcasts-you-follow-take-turns) or lets you pick from
   them, finds any other podcast by name, and asks about the music;
4. sets up alerts and sends a test message.

Every step after the first can be skipped. You still have to create the Spotify app
yourself, which setup explains; it is step 1 of the next section.

The list of podcasts you follow needs you to be logged in. A login made before
scaletta could read that list lacks the permission for it; setup then offers to log
you in again, which grants it. Without a login, podcasts are added by name or link.

Setup can be run again. It keeps the previous file as `config.toml.bak`, but settings
it does not ask about, such as `[rediscover]`, are not carried over to the new file.

How to answer:

- **Choices** are a menu: move with the arrow keys and press Enter.
- **Yes or no** takes a single key, `y` or `n`.
- **Podcasts you follow** are a checklist: tick the ones you want with Space, then
  press Enter.
- **Suggested answers**, such as the number of songs or the pattern, are shown with
  the question. Press Enter to accept one, or type your own.
- **Secrets** are not shown while you type them.

Answers can also be piped in, one per line, for instance to repeat a setup on another
machine: `scaletta setup < answers.txt`. Without a terminal, setup asks one plain line
per question.

The rest of this page explains each part, and how to set it by hand.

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

Copy [`config.example.toml`](config.example.toml) to scaletta's folder as `config.toml`
and put the two values in. [Where things are kept](#where-things-are-kept) says where
that folder is on your system; on Linux it is `~/.config/scaletta/`.

```toml
[spotify]
client_id = "your-client-id"
client_secret = "your-client-secret"
```

The two values can also come from the environment variables `SCALETTA_CLIENT_ID` and
`SCALETTA_CLIENT_SECRET`.

### 3. Log in

```bash
scaletta auth login
```

This prints a link. Open it in a browser **on the same computer**, approve the request,
and the terminal reports that you are logged in.

**On a server without a screen**, the browser on your own computer has to reach the
server. Connect with this instead of your usual `ssh` command, run `scaletta auth login`
in that session, and open the link on your own computer:

```bash
ssh -L 8888:127.0.0.1:8888 you@your-server
```

Spotify ends every login after 180 days, so this has to be repeated twice a year.
Check how long is left with:

```bash
scaletta auth status
```

Between those logins nothing needs doing: scaletta renews its access to Spotify by
itself every hour, scheduled runs and updates included.

**Permissions.** Spotify shows you every permission an app asks for, and an app cannot
add one to a login later: only a new browser login can. So the login asks up front for
everything a likely future feature could use (for example starting playback on a
speaker, or following a podcast the rotation found), not only for what today's features
use. Updates then do not need a new login. If yours is older than that list,
`scaletta auth status` says so; a login lacking a permission still works, and a feature
that needs it is left out with a note saying which permission and what to run.
`scaletta update` tells you right after installing when the new version would like a
new login.

### 4. Look around

These commands only read. A show or playlist can be given as its ID, its share link or
its URI.

```bash
scaletta spotify episodes https://open.spotify.com/show/6BRSvIBNQnB68GuoXJRCnQ
```

```bash
scaletta spotify search 'genre:"indie pop"' --limit 5
```

```bash
scaletta spotify top-tracks --range medium --count 10
```

`top-tracks` needs the login. The others also work without one, using only the app's
own credentials.

## Daily Drive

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
| `adapt_length` | Make the playlist longer or shorter from how far you get; see [A playlist as long as you listen](#a-playlist-as-long-as-you-listen). | `true` |
| `describe` | After each update, write what the playlist holds and when into its description. This replaces the description it had. | `true` |
| `podcasts`: `show` | A show to take episodes from. | |
| `podcasts`: `episodes` | How many episodes. | `1` |
| `podcasts`: `pinned` | Its episodes take the first podcast slots of the pattern, ahead of the other shows. | `false` |
| `podcasts`: `name` | What to call the show. | looked up |
| `podcasts`: `mode` | Which episodes to take; see [Choosing episodes](#choosing-episodes). | `newest` |
| `music.top_tracks` | How many of your most played tracks to choose from; `0` is off. Never fewer than three times `songs`; when the last four weeks hold too few, the last six months fill in. | `30` |
| `music.top_tracks_range` | `short`, `medium` or `long`. | `short` |
| `music.playlists` | Playlists to take songs from. | none |
| `music.genres` | Genres to discover music from. | none |
| `music.shares` | How the songs are divided among those three sources. | equal |
| `rotation` | Choose among the podcasts you follow; see [Let the podcasts you follow take turns](#let-the-podcasts-you-follow-take-turns). | off |

To find a show's link without leaving the terminal:

```bash
scaletta spotify shows "freakonomics"
```

#### Choosing episodes

Each show has a `mode`:

| Mode | What you get | Good for |
|---|---|---|
| `newest` | The newest episodes, leaving out any you have already heard (with a login). | News |
| `oldest_unplayed` | The oldest episodes you have not finished, oldest first. | A show you are working through in order |
| `alternate_if_finished` | The newest episode; once you have finished it, the newest unfinished episode of the first alternate show that has one. | Not hearing the same episode twice |

```toml
[[dailydrive.podcasts]]
show = "https://open.spotify.com/show/6z4NLXyHPga1UmSJsPK7G1"
mode = "oldest_unplayed"
# How many of the newest episodes to look through. The default is 50.
scan_limit = 100

[[dailydrive.podcasts]]
show = "https://open.spotify.com/show/3IM0lmZxpFAY7CwMuv9H4g"
mode = "alternate_if_finished"
alternates = [
    { show = "https://open.spotify.com/show/2mTUnDkuKUkhiueKcVWoP0" },
]
```

The last two modes depend on Spotify telling scaletta what you have finished, which
needs a login. Without one, the run stops and says so rather than guess. When every
episode that was checked is finished, `oldest_unplayed` falls back to the newest; when
a show and all its alternates are finished, that show is left out of this run.

Spotify's list of a show's episodes does not always agree with the app about what you
finished, so an episode that looks unheard there is checked again on its own before it
goes in. An episode already in the playlist stays there during a podcast refresh, even
once you have heard it.

#### Let the podcasts you follow take turns

If you follow more podcasts than one drive can hold, add a `[dailydrive.rotation]`
table and scaletta chooses among them for you, by how you actually listen:

```toml
[dailydrive.rotation]
minutes = 60               # podcast time per drive
long_episode_minutes = 40  # longer episodes only from tier A
topics = ["economia"]      # where to look for new podcasts (optional)
```

Every run looks at the ten newest episodes of each show you follow and how much of
them you heard. Spotify does not say *when* you listened, only how far you got.

Once a week the shows are ranked by that and put in tiers A, B, C... The tiers follow
how much you listen: tier A holds about as many shows as episodes you get through in
a drive, and each tier after it is half as big again and plays half as often, until
every show you follow has a tier. With 33 shows:

| You hear per drive | Tiers | The last tier plays |
|---|---|---|
| 2 episodes | A 2, B 3, C 5, D 7, E 10, F the rest | every 32 days |
| 3 episodes (the start) | A 3, B 5, C 7, D 10, E the rest | every 16 days |
| 8 episodes | A 8, B 12, C the rest | every 4 days |

So the more you listen, the bigger the tiers and the more often each show comes up.
A plays every day, B every 2 days, C every 4, D every 8, and so on.

A show plays only when it has a fresh episode you have not heard: a daily show's
for two days, a weekly show's for two weeks. Tier A goes in first, then B, and so on,
until `minutes` is used up, so on a busy day the lower tiers wait. Episodes longer
than `long_episode_minutes` come only from tier A. A show you start following
between two rankings waits in the last tier until the next one.

To fix the tiers instead, give their sizes and how often each plays, in days.
`every_days` has one more number than `tiers`, for the shows past them all:

```toml
[dailydrive.rotation]
tiers = [5, 7, 10]
every_days = [1, 2, 4, 7]
```

The drive itself counts: an episode it offered that you left alone twice in a row
moves its show down a tier until the next ranking. A day you do not listen at all
does not count against anything.

**New podcasts.** Spotify has no way to ask for similar podcasts, so scaletta makes
an educated guess: other shows by the makers of your tier A shows, then shows on your
`topics`, in a language your tier A shows use. It tries `discover_per_week` of them a
week (2 by default; `0` turns it off). One you listen to stays in the rotation; one
you skip twice is not tried again.

`scaletta dailydrive run --dry-run` lists every show with how it stands and why it
is in or out today. A `--podcasts-only` refresh keeps the shows the morning run
chose and does not change its mind halfway through the day.

The rotation needs a login, since that is the only way Spotify tells what you have
heard. Shows listed under `[[dailydrive.podcasts]]` are left to those settings, and
`exclude` keeps a followed show out.

#### A playlist as long as you listen

Before each full run, scaletta checks how far you got in the playlist it wrote last
time: songs from Spotify's list of recently played tracks (it says which playlist
they were played from), episodes from how far you got in them. Over the last three
drives you listened to:

- if you reached 90% of the playlist or more, the next one is about 15% longer than
  what you got through;
- if you stopped before 75%, it shrinks to what you got through, plus 10%.

Each drive counts at the length it had, so one short commute shortens the drive once,
not on each of the three runs that still look back at it.

This changes `songs` and the rotation's `minutes` together, between half and twice
what the settings say. Days you do not listen do not count. `--dry-run` shows what it
found under "Playlist length". It needs a login; `adapt_length = false` in
`[dailydrive]` turns it off.

Spotify keeps only your last 50 played tracks, and does not say what is playing right
now, so a drive is judged the next morning.

#### Where the songs come from

There are three sources: your top tracks, your playlists, and genre searches. Every
source that is switched on gets an equal share of the songs. To weight them yourself:

```toml
[dailydrive.music]
playlists = ["https://open.spotify.com/playlist/another-playlist-id"]
genres = ["indie pop", "jazz"]

[dailydrive.music.shares]
top_tracks = 35
playlists = 35
genres = 30
```

The numbers are proportions, so `7`, `7`, `6` means the same. A source left out of
`shares` supplies nothing. When a source cannot fill its share, the others make up
the difference.

No song appears twice. That holds even when Spotify lists one recording as several
tracks, on a single and on an album for instance: scaletta compares the recording's
own code where Spotify gives one, and title and artists otherwise.

The songs also change from day to day: songs from the last three drives are held back
and come back only when there is not enough else to choose from, those heard longest
ago first.

In a pattern, `P` is a podcast episode and `M` is a song, and the pattern repeats until
the items run out. Pinned shows take the first `P` slots, so they do not pile up at the
top. To see how one lays out a playlist, without touching Spotify:

```bash
scaletta dailydrive preview --pattern PMMM --episodes 3 --tracks 9
```

### 2. Look before it writes

```bash
scaletta dailydrive run --dry-run
```

This prints the playlist it would build and changes nothing.

### 3. Run it

```bash
scaletta dailydrive run
```

This replaces the playlist's contents. If any lookup fails, the run stops and the
playlist is left as it was.

### 4. Keep the podcasts fresh

Some shows publish many times a day. To bring in newer episodes without changing the
music:

```bash
scaletta dailydrive run --podcasts-only
```

This keeps the songs chosen by the last full run. When the shows have nothing newer
than what the playlist already holds, it changes nothing, so it is safe to run often.
Before any full run has happened it behaves like a full run.

A podcast refresh reuses the saved songs as they are, so after changing settings such
as `songs` or the music sources, do a full run to apply them.

## Listening history

Spotify remembers only the last 50 tracks you played. Asking for them regularly and
keeping every answer builds a history that Spotify itself does not give you.

### Record it

```bash
scaletta history sync
```

This fetches your latest plays and adds the ones not yet on record. Run it every hour
(the schedule below does): with more than 50 plays between two runs, the oldest are
lost, and scaletta tells you when that may have happened.

What you played before the first sync cannot be recovered, so the sooner it starts
running the better.

If you logged in before this feature existed, the login may lack the permission it
needs. `scaletta auth status` says so; run `scaletta auth login` again.

### Look at it

```bash
scaletta history stats
```

```text
The last 30 days (times in UTC)
  412 plays of 187 different tracks by 96 artists
  About 23 hours 40 minutes of music, counting every track at full length
  First play 2026-11-09, last play 2026-12-08

Top tracks
  1. Certe notti — Ligabue  (17 plays)
  ...

Top artists
  1. Ligabue  (42 plays)
  ...
```

| Option | Covers |
|---|---|
| `--days 7` | The last 7 days. Without any option: the last 30. |
| `--month 2026-12` | One month. |
| `--year 2026` | One year. |
| `--all` | Everything on record. |
| `--top 20` | Lists 20 tracks and artists instead of 10. |

To see the latest plays on record:

```bash
scaletta history recent
```

Things to know:

- **Music only.** Spotify does not report podcast episodes here.
- **Full lengths.** Spotify says which track was played, not how much of it. The
  listening time counts each play at the track's full length.
- **Every credited artist counts.** A track by two artists is a play for both.
- **UTC.** Days and months begin at midnight UTC.
- **It is one file.** The history is `history.db` in scaletta's folder, an SQLite
  database that any SQLite tool can open. Copy that file to back the history up.

## Rediscover

Fills a playlist with favourites you have stopped playing: tracks among your all-time
most played that are missing from what you play these days.

Create an empty playlist in Spotify and name it in `config.toml`:

```toml
[rediscover]
playlist = "https://open.spotify.com/playlist/your-playlist-id"
```

```bash
scaletta rediscover run --dry-run
```

```bash
scaletta rediscover run
```

| Setting | What it does | Default |
|---|---|---|
| `playlist` | The playlist to fill. **Its contents are replaced on every run.** | required |
| `songs` | How many songs. | `30` |
| `missing_from` | A favourite is forgotten when it is absent from your top tracks of this range: `short` (about 4 weeks) or `medium` (about 6 months). | `medium` |
| `quiet_days` | With a listening history, also leave out anything played in the last this many days. `0` turns it off. | `90` |
| `shuffle` | Pick among the forgotten at random, so each run differs. When off, the highest ranked are taken. | `true` |

It compares your 100 all-time top tracks with your 100 current ones. If you record
your [listening history](#listening-history), it is used as well, which catches tracks
you played recently without their reaching your top 100. When nothing is forgotten,
the playlist is left alone.

## Time capsule

Saves the tracks you played most over the last four weeks to a new playlist named
after the month, such as `Top tracks 2026-11`. Run on the 1st of every month, it
leaves one playlist per month behind.

```bash
scaletta capsule run --dry-run
```

```bash
scaletta capsule run
```

It needs no settings. To change the defaults:

```toml
[capsule]
songs = 30
name = "Top tracks {month}"
public = false
```

Things to know:

- **Named after last month.** Run on the 1st, the last four weeks are the month that
  just ended, so that is the name the playlist gets. `--month 2026-11` chooses another
  name; it does not change which tracks are saved.
- **Safe to repeat.** scaletta remembers which playlist it made for which month, in
  `capsules.json`. Running it again for the same month updates that playlist instead of
  creating a second one.
- **"Most played" is Spotify's own measure** of your last four weeks or so, not an
  exact count for the calendar month.

## Run it on a server

scaletta is a single file that starts, does its work and exits. It needs no container
and no service: the system's scheduler runs it.

On Linux, `crontab -e` opens your schedule. These lines choose new songs every morning
at 04:00, look for newer episodes at five past every hour, record what you played at
35 past every hour, and check the login every morning at 09:00. The last two refresh
the forgotten favourites every Monday and save the time capsule on the 1st:

```text
0 4 * * * /usr/local/bin/scaletta --notify dailydrive run >> $HOME/scaletta.log 2>&1
5 * * * * /usr/local/bin/scaletta --notify dailydrive run --podcasts-only >> $HOME/scaletta.log 2>&1
35 * * * * /usr/local/bin/scaletta --notify history sync >> $HOME/scaletta.log 2>&1
0 9 * * * /usr/local/bin/scaletta --notify auth status --fail-within 7 >> $HOME/scaletta.log 2>&1
20 4 * * 1 /usr/local/bin/scaletta --notify rediscover run >> $HOME/scaletta.log 2>&1
40 4 1 * * /usr/local/bin/scaletta --notify capsule run >> $HOME/scaletta.log 2>&1
```

Leave out the lines for features you do not use.

`--notify` sends you a message when the command fails; set it up under
[Alerts](#alerts) first, or leave the option out.

If you built it yourself, the program is at `$HOME/.cargo/bin/scaletta` instead.

Things to know:

- **Time zone.** Times are in the server's own time zone, and most servers run on UTC.
  `date` shows what the server thinks the time is. To use your own time, set the
  server's zone and restart cron: `sudo timedatectl set-timezone Europe/Rome`, then
  `sudo systemctl restart cron`.
- **Different minutes.** Keep the jobs on different minutes, as above, so they never
  run at once.
- **The login expires.** After 180 days every run fails with
  `the Spotify login has expired`, until you run `scaletta auth login` again. The third
  line above warns you a week ahead.
- **The same user.** Schedule the jobs as the user who ran `scaletta auth login`,
  because the login is kept in that user's folder.
- **Plain logs.** Output written to a log file has no colours and no spinners; see
  [How the output looks](#how-the-output-looks).

## Alerts

A scheduled run has nobody watching it. With alerts set up, scaletta sends you a
message when a command started with `--notify` fails. Two services are supported, both
free; use either or both.

### ntfy

[ntfy](https://ntfy.sh) needs no account. Install its app on your phone, subscribe to a
topic name you make up, and put the same name in `config.toml`:

```toml
[notify]
ntfy = "https://ntfy.sh/scaletta-a-long-name-only-you-know"
```

Anyone who knows the topic name can read what is sent to it, so make it long and
random. The messages hold the command that failed and its error text, never your
secrets.

### Telegram

1. In Telegram, talk to **@BotFather**, send `/newbot` and follow it. It gives you a
   token.
2. Send any message to your new bot.
3. Open `https://api.telegram.org/bot<token>/getUpdates` in a browser, with your token
   in place of `<token>`, and find `"chat":{"id":` followed by a number.

```toml
[notify.telegram]
bot_token = "123456:the-token-from-botfather"
chat_id = "123456789"
```

### Try it

```bash
scaletta notify test
```

### What triggers an alert

- **A failed command**, when it was started with `--notify`. The option can go before
  or after the command: `scaletta --notify dailydrive run`.
- **A login about to expire**: `scaletta --notify auth status --fail-within 7` fails,
  and so alerts, when the login is missing, has expired, expires within 7 days, or
  lacks a permission a feature uses (Daily Drive then runs without that part).

The same alert is not repeated for 12 hours, so an hourly job that keeps failing does
not message you every hour. A different error is sent at once.

## Commands

Every command explains itself with `--help`.

| Command | What it does | Changes anything on Spotify? |
|---|---|---|
| `scaletta setup` | Asks questions and writes the settings file. | Only if you let it create the Daily Drive playlist |
| `scaletta auth login` | Logs in through the browser. | No |
| `scaletta auth status` | Says whether you are logged in and for how much longer. | No |
| `scaletta auth status --fail-within <days>` | The same, but fails when the login ends within that many days. | No |
| `scaletta auth logout` | Forgets the saved login. | No |
| `scaletta dailydrive run` | Builds the playlist and replaces its contents and description. | **Yes** |
| `scaletta dailydrive run --dry-run` | Shows the playlist it would build. | No |
| `scaletta dailydrive run --podcasts-only` | Brings in newer episodes, keeping the songs. | **Yes**, if there are any |
| `scaletta dailydrive preview` | Shows how a pattern lays out placeholder items. | No |
| `scaletta spotify shows <name>` | Finds podcasts by name, with their links. | No |
| `scaletta spotify episodes <show>` | Lists a show's newest episodes. | No |
| `scaletta spotify search <query>` | Searches for tracks. | No |
| `scaletta spotify top-tracks` | Lists your most played tracks. | No |
| `scaletta spotify playlist <playlist>` | Lists the songs in a playlist. | No |
| `scaletta rediscover run` | Fills a playlist with forgotten favourites. | **Yes** |
| `scaletta rediscover run --dry-run` | Shows the forgotten favourites it found. | No |
| `scaletta capsule run` | Saves last month's top tracks to their own playlist. | **Yes**: creates or updates a playlist |
| `scaletta capsule run --dry-run` | Shows what it would save. | No |
| `scaletta history sync` | Records the tracks you played last. | No |
| `scaletta history stats` | Shows totals, top tracks and top artists for a period. | No |
| `scaletta history recent` | Lists the latest plays on record. | No |
| `scaletta notify test` | Sends a test message to your alert channels. | No |
| `scaletta update` | Installs the newest release of scaletta; see [Update](#update). | No |
| `scaletta update --check` | Says whether a newer version is out. | No |

### Options for every command

| Option | What it does |
|---|---|
| `--help` | Explains a command and its options, for example `scaletta dailydrive run --help`. |
| `--notify` | Sends an alert if the command fails; see [Alerts](#alerts). It can go before or after the command. |
| `--version` | Prints the version of scaletta. Only on `scaletta` itself. |

| Environment variable | What it does |
|---|---|
| `SCALETTA_DIR` | The folder for settings, login and history, instead of the [usual one](#where-things-are-kept). |
| `SCALETTA_CLIENT_ID`, `SCALETTA_CLIENT_SECRET` | The Spotify app's credentials, instead of those in `config.toml`. |
| `NO_COLOR` | Set to anything, turns colour off. |
| `CLICOLOR_FORCE` | Set to `1`, keeps colour on even when the output is not a terminal. |

### How the output looks

In a terminal, scaletta uses colour: headings are cyan, a finished step starts with a
green `✔`, a warning with a yellow `⚠`, and an error with a red `Error:`. Daily Drive
marks each item as podcast or music. While it waits on Spotify, a spinner shows that
it is working. Terminals that cannot show `✔` and `⚠` get `OK` and `!` instead.

When the output goes to a file or another program, as in the schedule under
[Run it on a server](#run-it-on-a-server), it is plain text without colour codes, and
no spinner is drawn, so logs stay readable.

## Where things are kept

Everything lives in one folder:

| System | Folder |
|---|---|
| Linux | `~/.config/scaletta/` |
| macOS | `~/Library/Application Support/scaletta/` |
| Windows | `%APPDATA%\scaletta\` |

Set the environment variable `SCALETTA_DIR` to use a different one.

| File | What it is | Who writes it |
|---|---|---|
| `config.toml` | Your settings, including the app's secret. | You |
| `token.json` | The Spotify login. Readable only by you. | `scaletta auth login` |
| `dailydrive-state.json` | What the last Daily Drive run put in the playlist, and what the podcast rotation has learned about each show. Deleting it makes the rotation start learning afresh. | `scaletta dailydrive run` |
| `history.db` | Every play recorded so far. Readable only by you. | `scaletta history sync` |
| `capsules.json` | Which playlist holds which month's time capsule. | `scaletta capsule run` |
| `last-alert.json` | The last alert sent, so it is not repeated at once. | `--notify` |
| `update-check.json` | When scaletta last looked for a new version, and what it found. | Any command run in a terminal |

Treat the first two like passwords.

## If something fails

| Message | What to do |
|---|---|
| `no Spotify client ID` | Create `config.toml` as in [step 2](#2-tell-scaletta-about-the-app). The message names the exact path. |
| `not logged in to Spotify` | Run `scaletta auth login`. |
| `the Spotify login has expired or was revoked` | Run `scaletta auth login` again. |
| `Daily Drive is not set up yet` | Add a `[dailydrive]` section to `config.toml`. |
| `Rediscover is not set up yet` | Add a `[rediscover]` section naming a playlist. |
| `this login does not include the permission ...` | The login is older than the feature. Run `scaletta auth login` again. |
| `no notification channel is set up` | Add a `[notify]` section; see [Alerts](#alerts). |
| `could not send the notification through ...` | Check the topic address or the bot token and chat ID, then run `scaletta notify test`. |
| `Spotify answered 403: User not registered in the Developer Dashboard` | On the app's settings page, add your Spotify account under User Management. |
| The browser shows `INVALID_CLIENT: Invalid redirect URI` | The redirect URI in the dashboard and in `config.toml` must be identical. |
| `no permission to replace ...` | scaletta is in a folder only the administrator may change. Run `sudo scaletta update`. |
| `the download does not match its checksum` | The download was damaged on the way. Nothing was installed; try again later. |
| After logging in on a server, the browser cannot reach `127.0.0.1` | The SSH connection was made without `-L 8888:127.0.0.1:8888`. See [step 3](#3-log-in). |

## Roadmap

Ideas, not promises:

- **Time capsule from the listening history**: the exact top tracks of a calendar
  month, counted from your own record instead of Spotify's rolling four weeks.
- **Several Daily Drive playlists**, each with its own shows, music and pattern.
- **Local time** in the listening history, instead of UTC.
- **Backup and restore** of playlists and liked songs.

## Development

The repository is a Cargo workspace.

| Crate | What it is |
|---|---|
| `crates/scaletta` | The `scaletta` command-line program. One subcommand per feature. |
| `crates/scaletta-core` | Shared pieces: data model, configuration, Spotify login and API client. |
| `crates/scaletta-dailydrive` | Daily Drive. |
| `crates/scaletta-history` | Listening history: the database and the statistics. |
| `crates/scaletta-playlists` | Small playlist builders: Rediscover and the time capsule. |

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
fake. GitHub runs the format check, the lints and the tests on every pull request.

A few extra checks run against the real Spotify and are skipped by default. They need
the app's credentials, but no login:

```bash
cargo test -p scaletta-core --test live -- --ignored
```

The default branch is `master`. Changes arrive as pull requests from plainly named
branches, for example `spotify-client`.

### Making a release

Releases make themselves. When a pull request that changes the program is merged into
`master`, the **Release** workflow raises `version` in `Cargo.toml` (and `Cargo.lock`),
commits that to `master` as "Release 0.3.1", builds the Linux programs and publishes
them on the releases page under the version with a `v` in front, for example `v0.3.1`.

A label on the pull request says how far the version goes up:

| Label | Example | Use it for |
| --- | --- | --- |
| `release: major` | 1.4.2 → 2.0.0 | Changes that break how scaletta is used |
| `release: minor` | 1.4.2 → 1.5.0 | New features |
| no label | 1.4.2 → 1.4.3 | Fixes and small changes |
| `release: none` | no release | Changes not worth a release on their own |

When several pull requests are merged before a release, the highest label wins. Pull
requests that only change documentation or the workflows never make a release.

To choose the version yourself, set `version` in the root `Cargo.toml`, run
`cargo build` so that `Cargo.lock` follows, and merge that. A version that has no
release yet is released as it is.

If a release fails part-way, open **Actions** on GitHub, choose **Release** and press
**Run workflow** on `master`. It makes the same check again.

A release that stops at **Publish the release** with `HTTP 403: Resource not accessible
by integration` means a change to `.github/workflows` was merged while it was being built.
GitHub does not let the workflow tag an older commit whose workflow files differ from
`master`. **Run workflow** on `master` publishes the same version from the current `master`.

## Credits

The Daily Drive feature re-implements the idea behind
[patdeg/dailydrive](https://github.com/patdeg/dailydrive) (MIT). Several of its
options come from pull requests contributors opened there:
[episode modes](https://github.com/patdeg/dailydrive/pull/11),
[duplicate removal and the playlist description](https://github.com/patdeg/dailydrive/pull/6),
and [alternate shows and source shares](https://github.com/patdeg/dailydrive/pull/17).

## License

[MIT](LICENSE)
