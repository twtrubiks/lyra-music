//! The play queue: the tracks, which one is current, and the repeat and
//! shuffle settings. Only the bookkeeping lives here; starting playback and
//! telling the audio player what comes next is the caller's job.

use std::collections::{HashMap, HashSet};

use crate::logic::playmode::{self, RepeatMode, Rng};
use crate::models::track::Track;

#[derive(Debug, Default)]
pub struct PlayQueue {
    tracks: Vec<Track>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffle: bool,
    shuffled: Vec<usize>,
}

/// What removing tracks from the queue did to playback.
#[derive(Debug, PartialEq, Eq)]
pub enum Removal {
    /// None of the removed tracks was queued.
    NotQueued,
    /// Queued tracks were removed; the current track goes on.
    Upcoming,
    /// The current track was removed. `next` is where to continue, in the
    /// queue as it is now; `None` when nothing is left to play.
    Current { next: Option<usize> },
}

impl PlayQueue {
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn track_at(&self, index: usize) -> Option<&Track> {
        self.tracks.get(index)
    }

    pub fn contains(&self, track_id: i64) -> bool {
        self.tracks.iter().any(|t| t.id == track_id)
    }

    pub fn index_of(&self, track_id: i64) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == track_id)
    }

    /// Replace the queue. A new queue invalidates the old shuffle order: a
    /// stale order of another length is silently ignored by `next_index`,
    /// and one of the same length would not start from the picked track.
    pub fn replace(&mut self, tracks: Vec<Track>, current: Option<usize>, rng: &mut Rng) {
        self.tracks = tracks;
        self.current = current;
        if self.shuffle {
            self.shuffled = playmode::generate_shuffled_indices(self.tracks.len(), current, rng);
        }
    }

    pub fn set_current(&mut self, index: Option<usize>) {
        self.current = index;
    }

    pub fn next_index(&self) -> Option<usize> {
        playmode::next_index(
            self.current,
            self.tracks.len(),
            self.repeat,
            self.shuffle,
            &self.shuffled,
        )
    }

    pub fn prev_index(&self) -> Option<usize> {
        playmode::prev_index(
            self.current,
            self.tracks.len(),
            self.repeat,
            self.shuffle,
            &self.shuffled,
        )
    }

    pub fn toggle_shuffle(&mut self, rng: &mut Rng) {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.shuffled =
                playmode::generate_shuffled_indices(self.tracks.len(), self.current, rng);
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.repeat = self.repeat.cycled();
    }

    /// Mirror a credited play into the queued copy of the track.
    pub fn add_play(&mut self, track_id: i64) {
        if let Some(track) = self.tracks.iter_mut().find(|t| t.id == track_id) {
            track.play_count += 1;
        }
    }

    /// Replace queued tracks whose id appears in `fresh` — after a library
    /// refetch a disk rename must refresh the queued `file_path` — without
    /// letting unrelated tracks into the queue.
    pub fn refresh_from(&mut self, fresh: &[Track]) {
        if self.tracks.is_empty() || fresh.is_empty() {
            return;
        }
        let by_id: HashMap<i64, &Track> = fresh.iter().map(|t| (t.id, t)).collect();
        for track in &mut self.tracks {
            if let Some(replacement) = by_id.get(&track.id) {
                *track = (*replacement).clone();
            }
        }
    }

    /// Take the entries at `removed` out, keeping `current` and the shuffle
    /// order pointing at the same tracks.
    fn remove_indices(&mut self, removed: &HashSet<usize>) {
        let shift = |idx: usize| idx - removed.iter().filter(|&&r| r < idx).count();
        let mut index = 0;
        self.tracks.retain(|_| {
            let keep = !removed.contains(&index);
            index += 1;
            keep
        });
        if self.shuffle && !self.shuffled.is_empty() {
            self.shuffled = self
                .shuffled
                .iter()
                .filter(|idx| !removed.contains(idx))
                .map(|&idx| shift(idx))
                .collect();
        }
        self.current = self.current.filter(|c| !removed.contains(c)).map(shift);
    }

    /// Take tracks out without touching playback: used when tracks leave the
    /// playlist the queue was started from. The current track stays even
    /// when listed — it keeps playing, and removing it would leave the queue
    /// with no position. Returns whether anything was removed.
    pub fn remove_upcoming(&mut self, track_ids: &HashSet<i64>) -> bool {
        let current_id = self.current.and_then(|c| self.tracks.get(c)).map(|t| t.id);
        let removed: HashSet<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| track_ids.contains(&t.id) && Some(t.id) != current_id)
            .map(|(i, _)| i)
            .collect();
        if removed.is_empty() {
            return false;
        }
        self.remove_indices(&removed);
        true
    }

    /// Re-arrange the queue to follow `track_ids`: used when the playlist it
    /// was started from is reordered. Queued tracks missing from `track_ids`
    /// (the current track after it left the playlist) keep their slot.
    /// Returns whether the order changed.
    pub fn reorder(&mut self, track_ids: &[i64]) -> bool {
        let rank: HashMap<i64, usize> = track_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        // Slots holding listed tracks, and the old positions that fill them.
        let slots: Vec<usize> = (0..self.tracks.len())
            .filter(|&i| rank.contains_key(&self.tracks[i].id))
            .collect();
        let mut sources = slots.clone();
        sources.sort_by_key(|&i| rank[&self.tracks[i].id]);
        if sources == slots {
            return false;
        }

        // new_index_of[old position] = new position
        let mut new_index_of: Vec<usize> = (0..self.tracks.len()).collect();
        for (&slot, &source) in slots.iter().zip(&sources) {
            new_index_of[source] = slot;
        }
        let mut reordered: Vec<Option<Track>> = vec![None; self.tracks.len()];
        for (old, track) in std::mem::take(&mut self.tracks).into_iter().enumerate() {
            reordered[new_index_of[old]] = Some(track);
        }
        self.tracks = reordered.into_iter().flatten().collect();
        self.current = self.current.map(|c| new_index_of[c]);
        if self.shuffle && !self.shuffled.is_empty() {
            for idx in &mut self.shuffled {
                *idx = new_index_of[*idx];
            }
        }
        true
    }

    /// Remove tracks that left the library (removed, trashed, or deleted on
    /// disk). When the current track is among them, playback continues at
    /// the next surviving track in play order.
    pub fn remove_tracks(&mut self, track_ids: &HashSet<i64>) -> Removal {
        let removed: HashSet<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| track_ids.contains(&t.id))
            .map(|(i, _)| i)
            .collect();
        if removed.is_empty() {
            return Removal::NotQueued;
        }
        let was_current = self.current.is_some_and(|c| removed.contains(&c));
        if !was_current {
            self.remove_indices(&removed);
            return Removal::Upcoming;
        }

        // Walk forward from the current position in play order, skipping
        // everything that is going away. Repeat-one would stay on the
        // removed track, so it walks as repeat-all.
        let walk_mode = if self.repeat == RepeatMode::One {
            RepeatMode::All
        } else {
            self.repeat
        };
        let step = |from: Option<usize>| {
            playmode::next_index(
                from,
                self.tracks.len(),
                walk_mode,
                self.shuffle,
                &self.shuffled,
            )
        };
        let mut candidate = step(self.current);
        let mut visited = HashSet::new();
        while let Some(c) = candidate {
            if !removed.contains(&c) || !visited.insert(c) {
                break;
            }
            candidate = step(Some(c));
        }
        let survivor = candidate.filter(|c| !removed.contains(c));
        let next = survivor.map(|c| c - removed.iter().filter(|&&r| r < c).count());

        self.remove_indices(&removed);
        Removal::Current { next }
    }

    /// Forget the queue position after the current track is gone and
    /// nothing follows.
    pub fn clear_current(&mut self) {
        self.current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::format::test_track;

    fn queue(ids: &[i64], current: Option<usize>) -> PlayQueue {
        let mut q = PlayQueue::default();
        let tracks = ids.iter().map(|&id| test_track(id, "t")).collect();
        q.replace(tracks, current, &mut Rng::seeded(7));
        q
    }

    fn ids(q: &PlayQueue) -> Vec<i64> {
        q.tracks().iter().map(|t| t.id).collect()
    }

    fn set(ids: &[i64]) -> HashSet<i64> {
        ids.iter().copied().collect()
    }

    fn current_id(q: &PlayQueue) -> Option<i64> {
        q.current_index().and_then(|c| q.track_at(c)).map(|t| t.id)
    }

    #[test]
    fn next_and_prev_follow_the_settings() {
        let mut q = queue(&[1, 2, 3], Some(2));
        assert_eq!(q.next_index(), None);
        q.cycle_repeat();
        assert_eq!(q.next_index(), Some(0));
        q.cycle_repeat();
        assert_eq!(q.next_index(), Some(2));
        assert_eq!(q.prev_index(), Some(2));
    }

    #[test]
    fn shuffle_starts_from_the_current_track() {
        let mut q = queue(&[1, 2, 3, 4, 5], Some(3));
        q.toggle_shuffle(&mut Rng::seeded(3));
        assert!(q.shuffle());
        assert_eq!(q.shuffled[0], 3);
        // A new queue gets a new order of its own length.
        q.replace(
            vec![test_track(8, "a"), test_track(9, "b")],
            Some(1),
            &mut Rng::seeded(3),
        );
        assert_eq!(q.shuffled.len(), 2);
        assert_eq!(q.shuffled[0], 1);
    }

    #[test]
    fn remove_upcoming_keeps_the_current_track_and_position() {
        let mut q = queue(&[1, 2, 3, 4], Some(2));
        assert!(q.remove_upcoming(&set(&[1, 3, 4])));
        assert_eq!(ids(&q), [2, 3]);
        assert_eq!(current_id(&q), Some(3));
        assert!(!q.remove_upcoming(&set(&[99])));
    }

    #[test]
    fn remove_upcoming_remaps_the_shuffle_order() {
        let mut q = queue(&[1, 2, 3, 4], Some(0));
        q.toggle_shuffle(&mut Rng::seeded(5));
        q.remove_upcoming(&set(&[2]));
        let mut order = q.shuffled.clone();
        order.sort_unstable();
        assert_eq!(order, [0, 1, 2]);
        assert_eq!(current_id(&q), Some(1));
    }

    #[test]
    fn reorder_follows_the_playlist_and_keeps_the_current_track() {
        let mut q = queue(&[1, 2, 3], Some(0));
        assert!(q.reorder(&[3, 1, 2]));
        assert_eq!(ids(&q), [3, 1, 2]);
        assert_eq!(current_id(&q), Some(1));
        assert!(!q.reorder(&[3, 1, 2]));
    }

    #[test]
    fn reorder_leaves_unlisted_tracks_in_their_slot() {
        // 2 is playing but no longer in the playlist.
        let mut q = queue(&[1, 2, 3], Some(1));
        assert!(q.reorder(&[3, 1]));
        assert_eq!(ids(&q), [3, 2, 1]);
        assert_eq!(current_id(&q), Some(2));
    }

    #[test]
    fn removing_unqueued_tracks_does_nothing() {
        let mut q = queue(&[1, 2], Some(0));
        assert_eq!(q.remove_tracks(&set(&[9])), Removal::NotQueued);
        assert_eq!(ids(&q), [1, 2]);
    }

    #[test]
    fn removing_upcoming_tracks_shifts_the_current_index() {
        let mut q = queue(&[1, 2, 3, 4], Some(2));
        assert_eq!(q.remove_tracks(&set(&[1, 4])), Removal::Upcoming);
        assert_eq!(ids(&q), [2, 3]);
        assert_eq!(current_id(&q), Some(3));
    }

    #[test]
    fn removing_the_current_track_continues_at_the_next_survivor() {
        let mut q = queue(&[1, 2, 3, 4], Some(1));
        // 2 (current) and 3 go: 4 is next, now at index 1.
        assert_eq!(
            q.remove_tracks(&set(&[2, 3])),
            Removal::Current { next: Some(1) }
        );
        assert_eq!(ids(&q), [1, 4]);
    }

    #[test]
    fn removing_the_last_track_stops_unless_repeating() {
        let mut q = queue(&[1, 2, 3], Some(2));
        assert_eq!(q.remove_tracks(&set(&[3])), Removal::Current { next: None });

        let mut q = queue(&[1, 2, 3], Some(2));
        q.cycle_repeat(); // repeat-all wraps to the first track
        assert_eq!(
            q.remove_tracks(&set(&[3])),
            Removal::Current { next: Some(0) }
        );
    }

    #[test]
    fn repeat_one_moves_on_when_its_track_is_removed() {
        let mut q = queue(&[1, 2, 3], Some(0));
        q.cycle_repeat();
        q.cycle_repeat();
        assert_eq!(q.repeat(), RepeatMode::One);
        assert_eq!(
            q.remove_tracks(&set(&[1])),
            Removal::Current { next: Some(0) }
        );
        assert_eq!(ids(&q), [2, 3]);
    }

    #[test]
    fn removing_everything_leaves_nothing_to_play() {
        let mut q = queue(&[1, 2], Some(0));
        q.cycle_repeat();
        assert_eq!(
            q.remove_tracks(&set(&[1, 2])),
            Removal::Current { next: None }
        );
        assert!(q.tracks().is_empty());
        assert_eq!(q.current_index(), None);
    }

    #[test]
    fn refresh_updates_queued_tracks_only() {
        let mut q = queue(&[1, 2], Some(0));
        let mut renamed = test_track(2, "t");
        renamed.file_path = "/new/2.mp3".to_string();
        q.refresh_from(&[renamed, test_track(9, "unrelated")]);
        assert_eq!(ids(&q), [1, 2]);
        assert_eq!(
            q.track_at(1).map(|t| t.file_path.as_str()),
            Some("/new/2.mp3")
        );
    }

    #[test]
    fn credited_play_is_mirrored() {
        let mut q = queue(&[1, 2], Some(0));
        q.add_play(2);
        q.add_play(7);
        assert_eq!(q.track_at(1).map(|t| t.play_count), Some(1));
    }
}
