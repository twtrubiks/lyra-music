//! Resuming a playlist where it was left (斷點續播).

use std::time::{Duration, Instant};

use crate::models::track::Track;

/// Minimum time between position saves while playing.
const SAVE_INTERVAL: Duration = Duration::from_secs(5);

/// Resolve a saved playlist position against the playlist's current tracks:
/// `(index, seconds)`. `None` when nothing was saved or the saved track has
/// since left the playlist; a position outside the track falls back to its start.
pub fn resolve_resume_target(
    tracks: &[Track],
    last_track_id: Option<i64>,
    last_position_secs: Option<f64>,
) -> Option<(usize, f64)> {
    let index = tracks.iter().position(|t| Some(t.id) == last_track_id)?;
    let duration = tracks[index].duration_secs;
    let secs = last_position_secs
        .filter(|&s| s > 0.0 && s < duration)
        .unwrap_or(0.0);
    Some((index, secs))
}

/// Decides when the playback position of a playlist-bound queue is written
/// to the database: at most every [`SAVE_INTERVAL`] while playing, at once on
/// a track change or a pause, never for a position already saved.
#[derive(Debug, Default)]
pub struct SaveThrottle {
    saved_at: Option<Instant>,
    track_id: Option<i64>,
    secs: Option<u64>,
}

impl SaveThrottle {
    /// Forget what was saved — called when the queue is bound to a new
    /// source, so the first save after it lands even for the same track.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether this position should be saved now. Records it when so.
    pub fn should_save(
        &mut self,
        track_id: i64,
        secs: f64,
        is_playing: bool,
        now: Instant,
    ) -> bool {
        let floored = if secs > 0.0 { secs as u64 } else { 0 };
        let track_changed = self.track_id != Some(track_id);
        if !track_changed {
            if self.secs == Some(floored) {
                return false;
            }
            let recently = self
                .saved_at
                .is_some_and(|at| now.saturating_duration_since(at) < SAVE_INTERVAL);
            if is_playing && recently {
                return false;
            }
        }
        self.saved_at = Some(now);
        self.track_id = Some(track_id);
        self.secs = Some(floored);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::format::test_track;

    #[test]
    fn resume_target_needs_a_saved_track_still_in_the_playlist() {
        let tracks = [test_track(1, "a"), test_track(2, "b")];
        assert_eq!(resolve_resume_target(&tracks, None, Some(10.0)), None);
        assert_eq!(resolve_resume_target(&tracks, Some(9), Some(10.0)), None);
        assert_eq!(
            resolve_resume_target(&tracks, Some(2), Some(10.0)),
            Some((1, 10.0))
        );
    }

    #[test]
    fn resume_position_outside_the_track_starts_over() {
        let tracks = [test_track(1, "a")]; // 180 s
        assert_eq!(
            resolve_resume_target(&tracks, Some(1), None),
            Some((0, 0.0))
        );
        assert_eq!(
            resolve_resume_target(&tracks, Some(1), Some(-1.0)),
            Some((0, 0.0))
        );
        assert_eq!(
            resolve_resume_target(&tracks, Some(1), Some(180.0)),
            Some((0, 0.0))
        );
        assert_eq!(
            resolve_resume_target(&tracks, Some(1), Some(500.0)),
            Some((0, 0.0))
        );
    }

    #[test]
    fn saves_are_throttled_while_playing() {
        let mut throttle = SaveThrottle::default();
        let start = Instant::now();
        assert!(throttle.should_save(1, 0.2, true, start));
        assert!(!throttle.should_save(1, 1.0, true, start + Duration::from_secs(1)));
        assert!(!throttle.should_save(1, 4.9, true, start + Duration::from_millis(4900)));
        assert!(throttle.should_save(1, 5.1, true, start + Duration::from_millis(5100)));
    }

    #[test]
    fn a_pause_or_a_track_change_saves_at_once() {
        let mut throttle = SaveThrottle::default();
        let start = Instant::now();
        assert!(throttle.should_save(1, 0.0, true, start));
        assert!(throttle.should_save(1, 2.5, false, start + Duration::from_secs(1)));
        assert!(throttle.should_save(2, 0.0, true, start + Duration::from_secs(2)));
    }

    #[test]
    fn the_same_second_is_not_saved_twice() {
        let mut throttle = SaveThrottle::default();
        let start = Instant::now();
        assert!(throttle.should_save(1, 7.2, false, start));
        assert!(!throttle.should_save(1, 7.9, false, start + Duration::from_secs(60)));
    }

    #[test]
    fn reset_lets_the_same_position_save_again() {
        let mut throttle = SaveThrottle::default();
        let start = Instant::now();
        assert!(throttle.should_save(1, 7.0, true, start));
        throttle.reset();
        assert!(throttle.should_save(1, 7.0, true, start));
    }
}
