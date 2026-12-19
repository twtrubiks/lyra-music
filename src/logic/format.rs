//! Display formatting and the search filter.

use crate::models::track::Track;

/// Seconds as `m:ss`.
pub fn format_duration(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs as u64
    } else {
        0
    };
    format!("{}:{:02}", total / 60, total % 60)
}

/// Total seconds as `35m` or `1h 20m`.
pub fn format_total_duration(total_secs: f64) -> String {
    let total_minutes = if total_secs.is_finite() && total_secs > 0.0 {
        total_secs as u64 / 60
    } else {
        0
    };
    let (hours, minutes) = (total_minutes / 60, total_minutes % 60);
    if hours == 0 {
        format!("{minutes}m")
    } else {
        format!("{hours}h {minutes}m")
    }
}

/// Sample rate as `44.1 kHz`, `48 kHz`, `800 Hz`.
pub fn format_sample_rate(hz: u32) -> String {
    if hz < 1000 {
        return format!("{hz} Hz");
    }
    let tenths = (f64::from(hz) / 100.0).round() as u64;
    if tenths.is_multiple_of(10) {
        format!("{} kHz", tenths / 10)
    } else {
        format!("{}.{} kHz", tenths / 10, tenths % 10)
    }
}

/// Bytes as `0 B`, `512 KB`, `3.4 MB`, `1.25 GB`.
pub fn format_file_size(bytes: i64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes.max(0) as f64;
    if b < KB {
        format!("{} B", bytes.max(0))
    } else if b < KB * KB {
        format!("{} KB", (b / KB).round())
    } else if b < KB * KB * KB {
        let mb = b / (KB * KB);
        if mb >= 100.0 {
            format!("{} MB", mb.round())
        } else {
            format!("{mb:.1} MB")
        }
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

/// True when the trimmed query matches title, artist or album, ignoring
/// case. An empty query matches everything.
pub fn matches_query(track: &Track, query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_lowercase();
    track.title.to_lowercase().contains(&lower)
        || track.artist.to_lowercase().contains(&lower)
        || track.album.to_lowercase().contains(&lower)
}

/// The tracks matching `query`, in their original order.
pub fn filter_tracks(tracks: &[Track], query: &str) -> Vec<Track> {
    tracks
        .iter()
        .filter(|t| matches_query(t, query))
        .cloned()
        .collect()
}

/// A track with the given id and title; other fields are filler.
#[cfg(test)]
pub fn test_track(id: i64, title: &str) -> Track {
    Track {
        id,
        file_path: format!("/music/{id}.mp3"),
        title: title.to_string(),
        artist: "Artist".to_string(),
        album: "Album".to_string(),
        album_artist: None,
        duration_secs: 180.0,
        cover_art: None,
        cover_art_path: None,
        file_size_bytes: 1024,
        play_count: 0,
        last_played_at: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(format_duration(0.0), "0:00");
        assert_eq!(format_duration(65.9), "1:05");
        assert_eq!(format_duration(3600.0), "60:00");
        assert_eq!(format_duration(f64::NAN), "0:00");
        assert_eq!(format_duration(-3.0), "0:00");
    }

    #[test]
    fn total_durations() {
        assert_eq!(format_total_duration(0.0), "0m");
        assert_eq!(format_total_duration(35.0 * 60.0), "35m");
        assert_eq!(format_total_duration(80.0 * 60.0), "1h 20m");
        assert_eq!(format_total_duration(100.0 * 3600.0), "100h 0m");
    }

    #[test]
    fn sample_rates() {
        assert_eq!(format_sample_rate(800), "800 Hz");
        assert_eq!(format_sample_rate(44_100), "44.1 kHz");
        assert_eq!(format_sample_rate(48_000), "48 kHz");
        assert_eq!(format_sample_rate(96_000), "96 kHz");
    }

    #[test]
    fn file_sizes() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(1023), "1023 B");
        assert_eq!(format_file_size(512 * 1024), "512 KB");
        assert_eq!(format_file_size(3_565_158), "3.4 MB");
        assert_eq!(format_file_size(150 * 1024 * 1024), "150 MB");
        assert_eq!(format_file_size(1_342_177_280), "1.25 GB");
    }

    #[test]
    fn search_matches_any_of_title_artist_album() {
        let mut track = test_track(1, "Sunny Day");
        track.artist = "Jay".to_string();
        track.album = "Fantasy".to_string();
        assert!(matches_query(&track, "  sunny "));
        assert!(matches_query(&track, "JAY"));
        assert!(matches_query(&track, "tas"));
        assert!(matches_query(&track, "   "));
        assert!(!matches_query(&track, "rain"));
    }

    #[test]
    fn filter_keeps_order() {
        // "q" appears in neither the filler artist nor the filler album
        let tracks = [
            test_track(1, "aq"),
            test_track(2, "zz"),
            test_track(3, "qa"),
        ];
        let found: Vec<i64> = filter_tracks(&tracks, "q").iter().map(|t| t.id).collect();
        assert_eq!(found, [1, 3]);
    }
}
