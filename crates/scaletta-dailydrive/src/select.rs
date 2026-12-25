use std::collections::{HashMap, HashSet};

use fastrand::Rng;
use scaletta_core::Track;

/// The songs each source came up with, before any are chosen.
#[derive(Debug, Default)]
pub struct Pools {
    /// The user's most played tracks.
    pub top_tracks: Vec<Track>,
    /// Tracks from the playlists named in the settings.
    pub playlists: Vec<Track>,
    /// Tracks found by searching for the configured genres.
    pub genres: Vec<Track>,
}

/// Chooses the songs for the playlist.
///
/// `weights` says how the `songs` are divided among the three sources, in
/// the order top tracks, playlists, genres. Only their proportions matter.
/// When a source cannot supply its share, the others fill in, so the result
/// has `songs` tracks whenever the sources hold that many between them.
///
/// The same song never appears twice, even when several sources return it
/// or Spotify lists it under more than one track.
///
/// `recent` holds the songs of the last drives, by URI, each with how
/// recently it was in one: the higher, the more recent. Within each source,
/// songs not in `recent` are taken first; recent ones only fill what is
/// left, the least recent first. Without this the same favourites came back
/// every day.
pub fn select_music(
    pools: Pools,
    weights: [u32; 3],
    songs: usize,
    shuffle: bool,
    recent: &HashMap<String, usize>,
    rng: &mut Rng,
) -> Vec<Track> {
    // One shared record of what was seen, so a song a later source offers
    // again is dropped there. Top tracks come first: they are the surest.
    let mut seen = Seen::default();
    let mut pools =
        [pools.top_tracks, pools.playlists, pools.genres].map(|pool| unique(pool, &mut seen));
    for pool in &mut pools {
        if shuffle {
            rng.shuffle(pool);
        }
        // `sort_by_key` is stable: songs with the same key keep the order
        // they had, so fresh songs stay shuffled (or in Spotify's order).
        pool.sort_by_key(|track| recent.get(&track.uri).copied().unwrap_or(0));
    }

    let targets = apportion(songs, weights);
    let mut chosen = Vec::with_capacity(songs);
    for (pool, target) in pools.iter_mut().zip(targets) {
        chosen.extend(take(pool, target));
    }
    // Some source fell short of its share: use what the others have left.
    for pool in &mut pools {
        let still_needed = songs - chosen.len();
        chosen.extend(take(pool, still_needed));
    }

    if shuffle {
        // Blend the sources instead of playing one after the other.
        rng.shuffle(&mut chosen);
    }
    chosen
}

/// Divides `total` among three weights so that the parts are whole numbers
/// and add up to `total` exactly.
///
/// Each part first gets its share rounded down. The units left over go, one
/// each, to the parts that lost the most by rounding. With all weights at
/// zero, nothing is given out.
pub fn apportion(total: usize, weights: [u32; 3]) -> [usize; 3] {
    let weight_sum: u64 = weights.iter().map(|&weight| u64::from(weight)).sum();
    if weight_sum == 0 {
        return [0; 3];
    }
    let total = total as u64;

    // Work in whole numbers: `total * weight` divided by the sum gives the
    // rounded-down share, and the remainder says how much rounding cost.
    let mut parts = [0u64; 3];
    let mut lost = [0u64; 3];
    for source in 0..3 {
        let exact = total * u64::from(weights[source]);
        parts[source] = exact / weight_sum;
        lost[source] = exact % weight_sum;
    }

    let mut left_over = total - parts.iter().sum::<u64>();
    while left_over > 0 {
        // The part that lost most; on a tie, the earlier source.
        let neediest = (0..3)
            .max_by_key(|&source| (lost[source], std::cmp::Reverse(source)))
            .unwrap_or(0);
        parts[neediest] += 1;
        lost[neediest] = 0;
        left_over -= 1;
    }
    parts.map(|part| part as usize)
}

/// What has been seen of the songs so far, in three ways a song can be
/// recognised.
#[derive(Default)]
struct Seen {
    uris: HashSet<String>,
    /// Recording codes. Two tracks with the same code are one recording.
    isrcs: HashSet<String>,
    /// Title and artists, tidied up. Catches the same song listed as
    /// separate tracks when Spotify gives no recording code.
    songs: HashSet<String>,
}

impl Seen {
    /// Records `track` and says whether it is a song not seen before.
    fn is_new(&mut self, track: &Track) -> bool {
        let song = song_key(track);
        let known = self.uris.contains(&track.uri)
            || track
                .isrc
                .as_ref()
                .is_some_and(|isrc| self.isrcs.contains(isrc))
            || self.songs.contains(&song);

        self.uris.insert(track.uri.clone());
        if let Some(isrc) = &track.isrc {
            self.isrcs.insert(isrc.clone());
        }
        self.songs.insert(song);
        !known
    }
}

/// Title and artists in a form that ignores capitals and spacing.
fn song_key(track: &Track) -> String {
    let tidy = |text: &str| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let artists: Vec<String> = track.artists.iter().map(|artist| tidy(artist)).collect();
    // A separator that cannot occur in a name keeps title and artists apart.
    format!("{}\u{1f}{}", tidy(&track.name), artists.join("\u{1f}"))
}

/// Keeps the first occurrence of each song.
fn unique(tracks: Vec<Track>, seen: &mut Seen) -> Vec<Track> {
    tracks
        .into_iter()
        .filter(|track| seen.is_new(track))
        .collect()
}

/// Removes up to `count` tracks from the front of `pool` and returns them.
fn take(pool: &mut Vec<Track>, count: usize) -> Vec<Track> {
    let count = count.min(pool.len());
    pool.drain(..count).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(prefix: &str, count: usize) -> Vec<Track> {
        (1..=count)
            .map(|n| Track {
                uri: format!("{prefix}{n}"),
                name: format!("Song {prefix}{n}"),
                artists: vec![],
                isrc: None,
            })
            .collect()
    }

    fn uris(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.uri.as_str()).collect()
    }

    fn count(chosen: &[Track], prefix: &str) -> usize {
        chosen
            .iter()
            .filter(|track| track.uri.starts_with(prefix))
            .count()
    }

    fn pools(top: usize, playlists: usize, genres: usize) -> Pools {
        Pools {
            top_tracks: tracks("t", top),
            playlists: tracks("p", playlists),
            genres: tracks("g", genres),
        }
    }

    /// Selection without shuffling, where the outcome is fully predictable.
    fn in_order(pools: Pools, weights: [u32; 3], songs: usize) -> Vec<Track> {
        select_music(
            pools,
            weights,
            songs,
            false,
            &HashMap::new(),
            &mut Rng::with_seed(1),
        )
    }

    #[test]
    fn shares_are_whole_numbers_that_add_up() {
        // 19 songs at 35-35-30: 6.65, 6.65 and 5.7. Rounded down that is 17;
        // the two spare go to genres (lost .7) and top tracks (lost .65,
        // and first of the tie).
        assert_eq!(apportion(19, [35, 35, 30]), [7, 6, 6]);
        assert_eq!(apportion(19, [1, 0, 0]), [19, 0, 0]);
        assert_eq!(apportion(19, [1, 0, 1]), [10, 0, 9]);
        assert_eq!(apportion(5, [1, 1, 0]), [3, 2, 0]);
        assert_eq!(apportion(10, [50, 0, 50]), [5, 0, 5]);
        assert_eq!(apportion(1, [1, 1, 1]), [1, 0, 0]);
        assert_eq!(apportion(0, [1, 1, 1]), [0, 0, 0]);
        assert_eq!(apportion(19, [0, 0, 0]), [0, 0, 0]);

        // Whatever the weights, nothing is lost or invented.
        for total in 0..40 {
            for weights in [[35, 35, 30], [1, 2, 3], [7, 0, 1], [0, 5, 5], [1, 1, 1]] {
                let parts = apportion(total, weights);
                assert_eq!(parts.iter().sum::<usize>(), total, "{total} by {weights:?}");
            }
        }
    }

    #[test]
    fn each_source_supplies_its_share() {
        let chosen = in_order(pools(20, 20, 20), [35, 35, 30], 19);
        assert_eq!(chosen.len(), 19);
        assert_eq!(count(&chosen, "t"), 7);
        assert_eq!(count(&chosen, "p"), 6);
        assert_eq!(count(&chosen, "g"), 6);
        // Unshuffled, the sources follow one another, each in its own order.
        assert_eq!(
            uris(&chosen)[..8],
            ["t1", "t2", "t3", "t4", "t5", "t6", "t7", "p1"]
        );
    }

    #[test]
    fn a_source_with_no_weight_supplies_nothing_while_others_can() {
        let chosen = in_order(pools(20, 20, 20), [1, 0, 1], 6);
        assert_eq!(uris(&chosen), ["t1", "t2", "t3", "g1", "g2", "g3"]);
    }

    #[test]
    fn other_sources_fill_in_when_one_runs_short() {
        // Top tracks should give 3 of 6 but have only 1.
        let chosen = in_order(pools(1, 0, 10), [1, 0, 1], 6);
        assert_eq!(uris(&chosen), ["t1", "g1", "g2", "g3", "g4", "g5"]);

        // Genres should give 3 but have only 1: top tracks make up for it.
        let chosen = in_order(pools(10, 0, 1), [1, 0, 1], 6);
        assert_eq!(uris(&chosen), ["t1", "t2", "t3", "g1", "t4", "t5"]);
    }

    #[test]
    fn returns_what_there_is_when_there_is_not_enough() {
        let chosen = in_order(pools(2, 0, 1), [1, 0, 1], 10);
        assert_eq!(uris(&chosen), ["t1", "t2", "g1"]);
        assert!(in_order(pools(0, 0, 0), [1, 1, 1], 10).is_empty());
        assert!(in_order(pools(3, 3, 3), [1, 1, 1], 0).is_empty());
    }

    #[test]
    fn the_same_track_from_two_sources_is_chosen_once() {
        // Both playlists and genres offer t1 and t2 again.
        let mut playlists = tracks("t", 2);
        playlists.extend(tracks("p", 2));
        let mut genres = tracks("t", 1);
        genres.extend(tracks("g", 2));
        let pools = Pools {
            top_tracks: tracks("t", 3),
            playlists,
            genres,
        };

        let chosen = in_order(pools, [1, 1, 1], 10);
        assert_eq!(uris(&chosen), ["t1", "t2", "t3", "p1", "p2", "g1", "g2"]);
    }

    #[test]
    fn the_same_recording_under_two_tracks_is_chosen_once() {
        let track = |uri: &str, name: &str, artist: &str, isrc: Option<&str>| Track {
            uri: uri.to_string(),
            name: name.to_string(),
            artists: vec![artist.to_string()],
            isrc: isrc.map(str::to_string),
        };
        let pools = Pools {
            top_tracks: vec![
                track(
                    "album-version",
                    "Certe notti",
                    "Ligabue",
                    Some("ITB269500072"),
                ),
                track("no-code", "Il mio canto libero", "Lucio Battisti", None),
            ],
            playlists: vec![
                // The same recording, released again: same code, other title.
                track(
                    "best-of-version",
                    "Certe notti (Remastered)",
                    "Ligabue",
                    Some("ITB269500072"),
                ),
                // No code, but the same title and artist, spelled differently.
                track(
                    "other-listing",
                    "il  mio canto LIBERO",
                    "lucio battisti",
                    None,
                ),
                // Same title by someone else is a different song.
                track("cover", "Certe notti", "Somebody Else", None),
            ],
            genres: vec![],
        };

        let chosen = in_order(pools, [1, 1, 0], 10);
        assert_eq!(uris(&chosen), ["album-version", "no-code", "cover"]);
    }

    #[test]
    fn songs_from_the_last_drives_wait_their_turn() {
        // Yesterday had t1 and t2, the day before t3.
        let recent: HashMap<String, usize> = [("t1", 3), ("t2", 3), ("t3", 2)]
            .into_iter()
            .map(|(uri, age)| (uri.to_string(), age))
            .collect();
        let pick = |songs: usize, shuffle: bool| {
            let chosen = select_music(
                pools(5, 0, 0),
                [1, 0, 0],
                songs,
                shuffle,
                &recent,
                &mut Rng::with_seed(7),
            );
            let mut found: Vec<String> = chosen.iter().map(|t| t.uri.clone()).collect();
            found.sort();
            found
        };
        // Enough fresh songs: none of the recent ones.
        assert_eq!(pick(2, false), ["t4", "t5"]);
        assert_eq!(pick(2, true), ["t4", "t5"]);
        // One short: the one heard longest ago fills in.
        assert_eq!(pick(3, true), ["t3", "t4", "t5"]);
    }

    #[test]
    fn shuffling_keeps_the_shares_and_changes_the_order() {
        let pick = |seed: u64| {
            select_music(
                pools(30, 30, 30),
                [35, 35, 30],
                19,
                true,
                &HashMap::new(),
                &mut Rng::with_seed(seed),
            )
        };
        let first = pick(1);
        let second = pick(2);

        for chosen in [&first, &second] {
            assert_eq!(chosen.len(), 19);
            assert_eq!(count(chosen, "t"), 7);
            assert_eq!(count(chosen, "p"), 6);
            assert_eq!(count(chosen, "g"), 6);
            let distinct: HashSet<&str> = uris(chosen).into_iter().collect();
            assert_eq!(distinct.len(), 19);
        }
        // Different seeds give different playlists; the same seed repeats.
        assert_ne!(uris(&first), uris(&second));
        assert_eq!(uris(&first), uris(&pick(1)));
        // And the sources are blended, not played one after the other.
        let leading_top = first
            .iter()
            .take_while(|track| track.uri.starts_with('t'))
            .count();
        assert!(leading_top < 7, "{:?}", uris(&first));
    }
}
