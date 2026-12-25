use scaletta_core::{Episode, Item, Track};

use crate::pattern::{MixPattern, Slot};

/// Decides the order of a Daily Drive playlist.
///
/// The pattern is followed slot by slot, taking the next episode for `P`
/// and the next track for `M`, and starting over when it ends. `pinned`
/// episodes (a news briefing, say) take the first `P` slots, in the order
/// given, and the other episodes the slots after them. Pinned episodes used
/// to stand together before the pattern started, which put several
/// episodes in a row at the top of the playlist. As soon as one kind runs
/// out, everything left of the other kind is appended.
///
/// Every input item appears exactly once in the result, and items of the
/// same kind keep the order they were given in.
pub fn mix(
    pinned: Vec<Episode>,
    episodes: Vec<Episode>,
    tracks: Vec<Track>,
    pattern: &MixPattern,
) -> Vec<Item> {
    let mut playlist = Vec::with_capacity(pinned.len() + episodes.len() + tracks.len());
    // `chain` joins two iterators end to end, like walking one array and
    // then the next: pinned episodes are handed out first.
    let mut episodes = pinned.into_iter().chain(episodes).peekable();
    let mut tracks = tracks.into_iter().peekable();
    for slot in pattern.slots().iter().cycle() {
        if episodes.peek().is_none() || tracks.peek().is_none() {
            break;
        }
        let next = match slot {
            Slot::Podcast => episodes.next().map(Item::from),
            Slot::Music => tracks.next().map(Item::from),
        };
        playlist.extend(next);
    }
    // At most one of these still has items.
    playlist.extend(episodes.map(Item::from));
    playlist.extend(tracks.map(Item::from));
    playlist
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episodes(prefix: &str, count: usize) -> Vec<Episode> {
        (1..=count)
            .map(|n| Episode {
                uri: format!("{prefix}{n}"),
                name: format!("Episode {n}"),
                show: "Show".to_string(),
                ..Episode::default()
            })
            .collect()
    }

    fn tracks(count: usize) -> Vec<Track> {
        (1..=count)
            .map(|n| Track {
                uri: format!("t{n}"),
                name: format!("Song {n}"),
                artists: vec!["Artist".to_string()],
                isrc: None,
            })
            .collect()
    }

    /// Runs `mix` and returns the URIs joined by spaces, e.g. `"e1 t1 t2"`.
    fn order(pinned: usize, episode_count: usize, track_count: usize, pattern: &str) -> String {
        let playlist = mix(
            episodes("n", pinned),
            episodes("e", episode_count),
            tracks(track_count),
            &pattern.parse().unwrap(),
        );
        let uris: Vec<&str> = playlist.iter().map(Item::uri).collect();
        uris.join(" ")
    }

    #[test]
    fn follows_the_pattern_and_repeats_it() {
        assert_eq!(order(0, 2, 4, "PMM"), "e1 t1 t2 e2 t3 t4");
    }

    #[test]
    fn default_pattern_gives_four_songs_per_episode() {
        let playlist = mix(vec![], episodes("e", 2), tracks(8), &MixPattern::default());
        let uris: Vec<&str> = playlist.iter().map(Item::uri).collect();
        assert_eq!(uris.join(" "), "e1 t1 t2 t3 t4 e2 t5 t6 t7 t8");
    }

    #[test]
    fn appends_leftover_tracks_once_episodes_run_out() {
        assert_eq!(order(0, 2, 6, "PMM"), "e1 t1 t2 e2 t3 t4 t5 t6");
    }

    #[test]
    fn appends_leftover_episodes_once_tracks_run_out() {
        assert_eq!(order(0, 3, 2, "PMM"), "e1 t1 t2 e2 e3");
    }

    #[test]
    fn pattern_may_start_with_music() {
        assert_eq!(order(0, 1, 4, "MMP"), "t1 t2 e1 t3 t4");
    }

    #[test]
    fn pinned_episodes_take_the_first_podcast_slots() {
        assert_eq!(order(2, 1, 6, "PMM"), "n1 t1 t2 n2 t3 t4 e1 t5 t6");
        // A pattern that starts with music keeps doing so.
        assert_eq!(order(1, 1, 4, "MMP"), "t1 t2 n1 t3 t4 e1");
    }

    #[test]
    fn handles_missing_kinds() {
        assert_eq!(order(0, 0, 0, "PMM"), "");
        assert_eq!(order(0, 0, 3, "PMM"), "t1 t2 t3");
        assert_eq!(order(0, 2, 0, "PMM"), "e1 e2");
        assert_eq!(order(1, 0, 0, "PMM"), "n1");
    }

    /// Whatever the sizes and pattern, nothing is lost, duplicated or reordered
    /// within its own kind.
    #[test]
    fn keeps_every_item_once_and_in_order() {
        for pattern in ["P", "M", "PM", "PMMMM", "MMMPMMMM", "PPM"] {
            for episode_count in 0..5 {
                for track_count in 0..12 {
                    let result = order(1, episode_count, track_count, pattern);
                    let uris: Vec<&str> = result.split_whitespace().collect();

                    let kind = |prefix: char| -> Vec<String> {
                        uris.iter()
                            .filter(|uri| uri.starts_with(prefix))
                            .map(|uri| uri.to_string())
                            .collect()
                    };
                    let expected = |prefix: char, count: usize| -> Vec<String> {
                        (1..=count).map(|n| format!("{prefix}{n}")).collect()
                    };

                    let case =
                        format!("{pattern} with {episode_count} episodes, {track_count} tracks");
                    let first_episode = uris.iter().find(|uri| !uri.starts_with('t'));
                    assert_eq!(first_episode, Some(&"n1"), "{case}");
                    assert_eq!(kind('e'), expected('e', episode_count), "{case}");
                    assert_eq!(kind('t'), expected('t', track_count), "{case}");
                    assert_eq!(uris.len(), 1 + episode_count + track_count, "{case}");
                }
            }
        }
    }
}
