use std::collections::HashSet;

use fastrand::Rng;
use scaletta_core::Track;

/// Chooses the songs for the playlist.
///
/// `familiar` is music the user already knows (their playlists and most
/// played tracks); `discovery` is music found by genre. With both, about
/// half the songs come from each, the familiar side getting the odd one.
/// When one side cannot supply its share, the other fills in.
///
/// No song appears twice, even if several sources return it.
pub fn select_music(
    familiar: Vec<Track>,
    discovery: Vec<Track>,
    songs: usize,
    shuffle: bool,
    rng: &mut Rng,
) -> Vec<Track> {
    // One shared set, so a discovery track the user already has is dropped.
    let mut seen = HashSet::new();
    let mut familiar = unique(familiar, &mut seen);
    let mut discovery = unique(discovery, &mut seen);
    if shuffle {
        rng.shuffle(&mut familiar);
        rng.shuffle(&mut discovery);
    }

    let familiar_share = if discovery.is_empty() {
        songs
    } else {
        songs.div_ceil(2)
    };

    let mut chosen = take(&mut familiar, familiar_share);
    let still_needed = songs - chosen.len();
    chosen.extend(take(&mut discovery, still_needed));
    // Discovery came up short: use what is left of the familiar music.
    let still_needed = songs - chosen.len();
    chosen.extend(take(&mut familiar, still_needed));

    if shuffle {
        // Blend the two halves instead of playing one after the other.
        rng.shuffle(&mut chosen);
    }
    chosen
}

/// Keeps the first occurrence of each track, going by URI.
fn unique(tracks: Vec<Track>, seen: &mut HashSet<String>) -> Vec<Track> {
    tracks
        .into_iter()
        // `insert` returns false when the URI was already in the set.
        .filter(|track| seen.insert(track.uri.clone()))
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

    /// Selection without shuffling, where the outcome is fully predictable.
    fn in_order(familiar: Vec<Track>, discovery: Vec<Track>, songs: usize) -> Vec<Track> {
        select_music(familiar, discovery, songs, false, &mut Rng::with_seed(1))
    }

    #[test]
    fn without_discovery_every_song_is_familiar() {
        let chosen = in_order(tracks("f", 10), vec![], 4);
        assert_eq!(uris(&chosen), ["f1", "f2", "f3", "f4"]);
    }

    #[test]
    fn with_discovery_the_songs_are_split_in_half() {
        let chosen = in_order(tracks("f", 10), tracks("d", 10), 5);
        // Five songs: three familiar (the odd one), two discovery.
        assert_eq!(uris(&chosen), ["f1", "f2", "f3", "d1", "d2"]);
    }

    #[test]
    fn discovery_fills_in_when_familiar_music_runs_short() {
        let chosen = in_order(tracks("f", 1), tracks("d", 10), 6);
        assert_eq!(uris(&chosen), ["f1", "d1", "d2", "d3", "d4", "d5"]);
    }

    #[test]
    fn familiar_music_fills_in_when_discovery_runs_short() {
        let chosen = in_order(tracks("f", 10), tracks("d", 1), 6);
        assert_eq!(uris(&chosen), ["f1", "f2", "f3", "d1", "f4", "f5"]);
    }

    #[test]
    fn returns_what_there_is_when_there_is_not_enough() {
        let chosen = in_order(tracks("f", 2), tracks("d", 1), 10);
        assert_eq!(uris(&chosen), ["f1", "f2", "d1"]);
        assert!(in_order(vec![], vec![], 10).is_empty());
        assert!(in_order(tracks("f", 3), tracks("d", 3), 0).is_empty());
    }

    #[test]
    fn a_song_is_never_chosen_twice() {
        // f1 comes from two familiar sources, and discovery returns f2 again.
        let mut familiar = tracks("f", 3);
        familiar.extend(tracks("f", 1));
        let mut discovery = tracks("f", 2).split_off(1);
        discovery.extend(tracks("d", 2));

        let chosen = in_order(familiar, discovery, 10);
        assert_eq!(uris(&chosen), ["f1", "f2", "f3", "d1", "d2"]);
    }

    #[test]
    fn shuffling_keeps_the_split_and_changes_the_order() {
        let pick = |seed: u64| {
            select_music(
                tracks("f", 30),
                tracks("d", 30),
                19,
                true,
                &mut Rng::with_seed(seed),
            )
        };
        let first = pick(1);
        let second = pick(2);

        for chosen in [&first, &second] {
            assert_eq!(chosen.len(), 19);
            assert_eq!(count(chosen, "f"), 10);
            assert_eq!(count(chosen, "d"), 9);
            let distinct: HashSet<&str> = uris(chosen).into_iter().collect();
            assert_eq!(distinct.len(), 19);
        }
        // Different seeds give different playlists; the same seed repeats.
        assert_ne!(uris(&first), uris(&second));
        assert_eq!(uris(&first), uris(&pick(1)));
        // And the two halves are blended, not played one after the other.
        let leading_familiar = first.iter().take_while(|t| t.uri.starts_with('f')).count();
        assert!(leading_familiar < 10, "{:?}", uris(&first));
    }
}
