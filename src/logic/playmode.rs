//! What plays next, given the repeat and shuffle settings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// off → repeat-all → repeat-one → off.
    #[must_use]
    pub fn cycled(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// A small xorshift generator: shuffling a play queue needs no more, and it
/// keeps a random-number crate out of the dependencies.
pub struct Rng(u64);

impl Rng {
    pub fn seeded(seed: u64) -> Self {
        // xorshift must not start at zero
        Self(seed | 1)
    }

    /// Seeded from the standard library's per-process random hasher keys.
    pub fn from_entropy() -> Self {
        use std::hash::{BuildHasher, Hasher};
        let seed = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        Self::seeded(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Uniform-enough value in `0..bound` (`bound` > 0).
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// Fisher–Yates shuffle of `0..length`. `current_index` is moved to the
/// front, so the playing track is the first of the shuffled order.
pub fn generate_shuffled_indices(
    length: usize,
    current_index: Option<usize>,
    rng: &mut Rng,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..length).collect();
    for i in (1..indices.len()).rev() {
        let j = rng.below(i + 1);
        indices.swap(i, j);
    }
    if let Some(current) = current_index
        && let Some(pos) = indices.iter().position(|&i| i == current)
    {
        indices.swap(0, pos);
    }
    indices
}

/// Queue index of the next track, or `None` when playback should stop.
pub fn next_index(
    current_index: Option<usize>,
    queue_length: usize,
    repeat_mode: RepeatMode,
    shuffle_enabled: bool,
    shuffled_indices: &[usize],
) -> Option<usize> {
    if queue_length == 0 {
        return None;
    }
    if repeat_mode == RepeatMode::One {
        return current_index;
    }

    if shuffle_enabled && shuffled_indices.len() == queue_length {
        let shuffle_pos = current_index.and_then(|c| shuffled_indices.iter().position(|&i| i == c));
        // A current index missing from the order starts at its beginning.
        let following = shuffle_pos.map_or(0, |pos| pos + 1);
        if following < shuffled_indices.len() {
            return Some(shuffled_indices[following]);
        }
        return (repeat_mode == RepeatMode::All).then(|| shuffled_indices[0]);
    }

    match current_index {
        None => Some(0),
        Some(current) if current + 1 < queue_length => Some(current + 1),
        Some(_) => (repeat_mode == RepeatMode::All).then_some(0),
    }
}

/// Queue index of the previous track, or `None` at the start.
pub fn prev_index(
    current_index: Option<usize>,
    queue_length: usize,
    repeat_mode: RepeatMode,
    shuffle_enabled: bool,
    shuffled_indices: &[usize],
) -> Option<usize> {
    if queue_length == 0 {
        return None;
    }
    if repeat_mode == RepeatMode::One {
        return current_index;
    }

    if shuffle_enabled && shuffled_indices.len() == queue_length {
        let shuffle_pos = current_index.and_then(|c| shuffled_indices.iter().position(|&i| i == c));
        return match shuffle_pos {
            Some(pos) if pos > 0 => Some(shuffled_indices[pos - 1]),
            _ => (repeat_mode == RepeatMode::All)
                .then(|| shuffled_indices[shuffled_indices.len() - 1]),
        };
    }

    match current_index {
        Some(current) if current > 0 => Some(current - 1),
        _ => (repeat_mode == RepeatMode::All).then(|| queue_length - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_is_a_permutation_starting_at_the_current_track() {
        let mut rng = Rng::seeded(42);
        for current in 0..10 {
            let order = generate_shuffled_indices(10, Some(current), &mut rng);
            assert_eq!(order[0], current);
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..10).collect::<Vec<_>>());
        }
    }

    #[test]
    fn shuffle_of_empty_and_single_queue() {
        let mut rng = Rng::seeded(1);
        assert!(generate_shuffled_indices(0, None, &mut rng).is_empty());
        assert_eq!(generate_shuffled_indices(1, Some(0), &mut rng), vec![0]);
    }

    #[test]
    fn sequential_next_stops_at_the_end_unless_repeating() {
        assert_eq!(next_index(Some(0), 3, RepeatMode::Off, false, &[]), Some(1));
        assert_eq!(next_index(Some(2), 3, RepeatMode::Off, false, &[]), None);
        assert_eq!(next_index(Some(2), 3, RepeatMode::All, false, &[]), Some(0));
        assert_eq!(next_index(None, 0, RepeatMode::All, false, &[]), None);
    }

    #[test]
    fn sequential_prev_stops_at_the_start_unless_repeating() {
        assert_eq!(prev_index(Some(1), 3, RepeatMode::Off, false, &[]), Some(0));
        assert_eq!(prev_index(Some(0), 3, RepeatMode::Off, false, &[]), None);
        assert_eq!(prev_index(Some(0), 3, RepeatMode::All, false, &[]), Some(2));
    }

    #[test]
    fn repeat_one_stays_on_the_current_track() {
        assert_eq!(
            next_index(Some(1), 3, RepeatMode::One, true, &[2, 1, 0]),
            Some(1)
        );
        assert_eq!(prev_index(Some(1), 3, RepeatMode::One, false, &[]), Some(1));
    }

    #[test]
    fn shuffle_follows_the_shuffled_order() {
        let order = [2, 0, 1];
        assert_eq!(
            next_index(Some(2), 3, RepeatMode::Off, true, &order),
            Some(0)
        );
        assert_eq!(
            next_index(Some(0), 3, RepeatMode::Off, true, &order),
            Some(1)
        );
        assert_eq!(next_index(Some(1), 3, RepeatMode::Off, true, &order), None);
        assert_eq!(
            next_index(Some(1), 3, RepeatMode::All, true, &order),
            Some(2)
        );
        assert_eq!(
            prev_index(Some(0), 3, RepeatMode::Off, true, &order),
            Some(2)
        );
        assert_eq!(prev_index(Some(2), 3, RepeatMode::Off, true, &order), None);
        assert_eq!(
            prev_index(Some(2), 3, RepeatMode::All, true, &order),
            Some(1)
        );
    }

    #[test]
    fn stale_shuffle_order_falls_back_to_sequential() {
        // Length differs from the queue: the order belongs to another queue.
        assert_eq!(
            next_index(Some(0), 3, RepeatMode::Off, true, &[1, 0]),
            Some(1)
        );
        assert_eq!(
            prev_index(Some(1), 3, RepeatMode::Off, true, &[1, 0]),
            Some(0)
        );
    }

    #[test]
    fn repeat_cycles_through_all_three_modes() {
        assert_eq!(RepeatMode::Off.cycled(), RepeatMode::All);
        assert_eq!(RepeatMode::All.cycled(), RepeatMode::One);
        assert_eq!(RepeatMode::One.cycled(), RepeatMode::Off);
    }
}
