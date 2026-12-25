use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use scaletta_core::{Track, write_atomic};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::plan::Plan;
use crate::rotation::RotationState;
use crate::usage::DriveUse;

/// What Daily Drive remembers between runs.
///
/// A full run chooses new songs. A podcast refresh keeps those songs and
/// only swaps in newer episodes, and for that it needs to know what the
/// last run wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The episodes in the playlist as last written, in playlist order.
    pub episode_uris: Vec<String>,
    /// The songs chosen by the last full run, in playlist order.
    pub tracks: Vec<Track>,
    /// When the playlist was last written (seconds since 1970).
    pub updated_at: u64,
    /// When the songs were last chosen.
    pub music_chosen_at: u64,
    /// What the podcast rotation chose and learned. Absent when it is off,
    /// and in files written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<RotationState>,
    /// Everything in the playlist as last written, in playlist order.
    #[serde(default)]
    pub item_uris: Vec<String>,
    /// How far the user got in the last drives, oldest first.
    #[serde(default)]
    pub uses: Vec<DriveUse>,
    /// How much longer or shorter than the settings the playlist is made.
    #[serde(default = "one")]
    pub length_factor: f64,
    /// The songs of the last few full runs, by URI, newest last. Absent in
    /// files written before it existed.
    #[serde(default)]
    pub recent_songs: Vec<Vec<String>>,
}

fn one() -> f64 {
    1.0
}

impl State {
    /// The state to remember after a full run wrote `plan`.
    pub fn after_full_run(plan: &Plan, now: u64) -> Self {
        State {
            episode_uris: plan.episode_uris(),
            tracks: plan.tracks(),
            updated_at: now,
            music_chosen_at: now,
            rotation: plan.rotation.clone(),
            item_uris: plan.uris(),
            uses: plan.uses.clone(),
            length_factor: plan.length_factor,
            recent_songs: plan.recent_songs.clone(),
        }
    }

    /// The state to remember after a podcast refresh wrote `plan`. The
    /// songs are still the ones from the last full run.
    pub fn after_refresh(plan: &Plan, previous: &State, now: u64) -> Self {
        State {
            episode_uris: plan.episode_uris(),
            tracks: plan.tracks(),
            updated_at: now,
            music_chosen_at: previous.music_chosen_at,
            rotation: previous.rotation.clone(),
            item_uris: plan.uris(),
            uses: previous.uses.clone(),
            length_factor: previous.length_factor,
            recent_songs: previous.recent_songs.clone(),
        }
    }

    /// The songs of the last full runs, newest last. A file from before
    /// they were kept still knows the songs of the last run.
    pub fn recent_songs(&self) -> Vec<Vec<String>> {
        if !self.recent_songs.is_empty() || self.tracks.is_empty() {
            return self.recent_songs.clone();
        }
        vec![self.tracks.iter().map(|track| track.uri.clone()).collect()]
    }
}

/// The file the state is kept in.
#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        StateStore { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `None` when no run has been recorded yet.
    pub fn load(&self) -> Result<Option<State>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(scaletta_core::Error::File {
                    action: "read",
                    path: self.path.clone(),
                    source,
                }
                .into());
            }
        };
        let state =
            serde_json::from_str(&text).map_err(|error| scaletta_core::Error::FileFormat {
                path: self.path.clone(),
                message: format!("{error}; a full `scaletta dailydrive run` writes it afresh"),
            })?;
        Ok(Some(state))
    }

    pub fn save(&self, state: &State) -> Result<()> {
        let json = serde_json::to_string_pretty(state).map_err(|error| {
            scaletta_core::Error::FileFormat {
                path: self.path.clone(),
                message: error.to_string(),
            }
        })?;
        write_atomic(&self.path, json.as_bytes(), false).map_err(|source| {
            scaletta_core::Error::File {
                action: "write",
                path: self.path.clone(),
                source,
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use scaletta_core::{Episode, Item};

    pub(crate) fn track(n: usize) -> Track {
        Track {
            uri: format!("saved{n}"),
            name: format!("Saved song {n}"),
            artists: vec!["Artist".to_string()],
            isrc: None,
        }
    }

    fn plan() -> Plan {
        Plan {
            items: vec![
                Item::Episode(Episode {
                    uri: "e1".to_string(),
                    name: "Episode".to_string(),
                    show: "Show".to_string(),
                    ..Episode::default()
                }),
                Item::Track(track(1)),
                Item::Track(track(2)),
            ],
            notes: vec![],
            rotation: None,
            rotation_report: vec![],
            uses: vec![],
            length_factor: 1.0,
            length_report: vec![],
            recent_songs: vec![],
        }
    }

    #[test]
    fn a_full_run_records_what_it_wrote_and_when() {
        let state = State::after_full_run(&plan(), 500);

        assert_eq!(state.episode_uris, ["e1"]);
        assert_eq!(state.tracks, [track(1), track(2)]);
        assert_eq!(state.updated_at, 500);
        assert_eq!(state.music_chosen_at, 500);
    }

    #[test]
    fn a_refresh_keeps_the_time_the_music_was_chosen() {
        let previous = State::after_full_run(&plan(), 500);
        let state = State::after_refresh(&plan(), &previous, 900);

        assert_eq!(state.updated_at, 900);
        assert_eq!(state.music_chosen_at, 500);
    }

    #[test]
    fn saves_and_loads_the_same_state() {
        let folder = tempfile::tempdir().unwrap();
        let store = StateStore::new(folder.path().join("state.json"));
        let state = State::after_full_run(&plan(), 500);

        assert_eq!(store.load().unwrap(), None);
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap(), Some(state));
    }

    #[test]
    fn reads_a_file_written_before_the_rotation_existed() {
        let folder = tempfile::tempdir().unwrap();
        let store = StateStore::new(folder.path().join("state.json"));
        fs::write(
            store.path(),
            r#"{"episode_uris":["e1"],"tracks":[],"updated_at":1,"music_chosen_at":1}"#,
        )
        .unwrap();

        let state = store.load().unwrap().unwrap();
        assert_eq!(state.rotation, None);
        assert!(state.item_uris.is_empty() && state.uses.is_empty());
        assert_eq!(state.length_factor, 1.0);
    }

    #[test]
    fn a_damaged_file_is_reported_with_the_way_out() {
        let folder = tempfile::tempdir().unwrap();
        let store = StateStore::new(folder.path().join("state.json"));
        fs::write(store.path(), "{ not json").unwrap();

        let message = store.load().unwrap_err().to_string();
        assert!(message.contains("state.json"), "{message}");
        assert!(
            message.contains("a full `scaletta dailydrive run`"),
            "{message}"
        );
    }
}
