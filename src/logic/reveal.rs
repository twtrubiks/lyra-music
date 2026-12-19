//! Which screen the main area shows, and "go to the playing track".

use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ActiveView {
    #[default]
    Library,
    Playlist(i64),
    Artists,
    ArtistDetail {
        artist: String,
    },
    Albums,
    AlbumDetail {
        album: String,
        artist: String,
    },
    MostPlayed,
}

/// How long a reveal request waits for a list to show the track (a playlist
/// view loads its tracks asynchronously). Past this it is ignored, so a
/// request that could not be served never fires on some later, unrelated
/// navigation.
pub const REVEAL_TIMEOUT: Duration = Duration::from_secs(3);

/// A pending "scroll this track into view" request, served by the track
/// list on screen once it lists the track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevealRequest {
    pub track_id: i64,
    pub at: Instant,
}

impl RevealRequest {
    pub fn is_fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) <= REVEAL_TIMEOUT
    }
}

pub struct RevealInput<'a> {
    pub active_view: &'a ActiveView,
    pub track_id: i64,
    /// The list on screen has the track right now.
    pub listed_in_view: bool,
    pub in_library: bool,
    pub source_playlist_id: Option<i64>,
    /// `(playlist id, its track ids)`.
    pub playlists: &'a [(i64, &'a [i64])],
}

/// Which view should show the track: the current one when it can, else the
/// playlist the queue came from, else the library. `None` when nothing can.
pub fn resolve_reveal_view(input: &RevealInput) -> Option<ActiveView> {
    let playlist_has_track = |id: i64| {
        input
            .playlists
            .iter()
            .any(|(pl, tracks)| *pl == id && tracks.contains(&input.track_id))
    };

    if input.listed_in_view {
        return Some(input.active_view.clone());
    }
    // A search may be hiding it; these views clear their search to show it.
    match input.active_view {
        ActiveView::Library if input.in_library => return Some(ActiveView::Library),
        ActiveView::Playlist(id) if playlist_has_track(*id) => {
            return Some(ActiveView::Playlist(*id));
        }
        _ => {}
    }

    if let Some(source) = input.source_playlist_id
        && playlist_has_track(source)
    {
        return Some(ActiveView::Playlist(source));
    }
    input.in_library.then_some(ActiveView::Library)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(
        active_view: &'a ActiveView,
        playlists: &'a [(i64, &'a [i64])],
    ) -> RevealInput<'a> {
        RevealInput {
            active_view,
            track_id: 7,
            listed_in_view: false,
            in_library: true,
            source_playlist_id: None,
            playlists,
        }
    }

    #[test]
    fn stays_when_the_current_list_has_the_track() {
        let view = ActiveView::MostPlayed;
        let got = resolve_reveal_view(&RevealInput {
            listed_in_view: true,
            ..input(&view, &[])
        });
        assert_eq!(got, Some(ActiveView::MostPlayed));
    }

    #[test]
    fn library_and_playlist_views_stay_even_when_a_search_hides_it() {
        let library = ActiveView::Library;
        assert_eq!(
            resolve_reveal_view(&input(&library, &[])),
            Some(ActiveView::Library)
        );

        let tracks: &[i64] = &[1, 7];
        let playlists = [(3, tracks)];
        let playlist = ActiveView::Playlist(3);
        assert_eq!(
            resolve_reveal_view(&input(&playlist, &playlists)),
            Some(ActiveView::Playlist(3))
        );
    }

    #[test]
    fn prefers_the_source_playlist_over_the_library() {
        let tracks: &[i64] = &[7];
        let playlists = [(3, tracks)];
        let view = ActiveView::Artists;
        let got = resolve_reveal_view(&RevealInput {
            source_playlist_id: Some(3),
            ..input(&view, &playlists)
        });
        assert_eq!(got, Some(ActiveView::Playlist(3)));
    }

    #[test]
    fn falls_back_to_the_library_then_to_nothing() {
        let other: &[i64] = &[1];
        let playlists = [(3, other)];
        let view = ActiveView::Playlist(3);
        let in_library = RevealInput {
            source_playlist_id: Some(3),
            ..input(&view, &playlists)
        };
        assert_eq!(resolve_reveal_view(&in_library), Some(ActiveView::Library));
        let nowhere = RevealInput {
            in_library: false,
            ..input(&view, &playlists)
        };
        assert_eq!(resolve_reveal_view(&nowhere), None);
    }

    #[test]
    fn requests_expire() {
        let at = Instant::now();
        let request = RevealRequest { track_id: 1, at };
        assert!(request.is_fresh(at + Duration::from_secs(3)));
        assert!(!request.is_fresh(at + Duration::from_millis(3001)));
    }
}
