//! Sorting the library list by a column.

use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale::Locale;

use serde::{Deserialize, Serialize};

use crate::models::track::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortColumn {
    Title,
    Artist,
    Album,
    PlayCount,
    DurationSecs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortConfig {
    pub column: SortColumn,
    pub direction: SortDirection,
}

impl Default for SortConfig {
    fn default() -> Self {
        Self {
            column: SortColumn::Title,
            direction: SortDirection::Asc,
        }
    }
}

/// The system's language for sorting, from the usual locale variables
/// (`zh_TW.UTF-8` becomes `zh-TW`). Anything unusable gives the root order.
fn system_locale() -> Locale {
    ["LC_ALL", "LC_COLLATE", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .and_then(|value| {
            let tag = value.split(['.', '@']).next()?.replace('_', "-");
            tag.parse().ok()
        })
        .unwrap_or(Locale::UNKNOWN)
}

/// The order the `WebView` version got from `Intl.Collator(undefined,
/// { sensitivity: 'base', numeric: true })`: the system language's own
/// alphabet, case and accents ignored, runs of digits compared by value.
fn collator_for(locale: Locale) -> CollatorBorrowed<'static> {
    let build = |locale: Locale| {
        let mut preferences = CollatorPreferences::from(locale);
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Primary);
        Collator::try_new(preferences, options)
    };
    build(locale)
        .or_else(|_| build(Locale::UNKNOWN))
        .expect("the root collation is compiled in")
}

fn collator() -> &'static CollatorBorrowed<'static> {
    static COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    COLLATOR.get_or_init(|| collator_for(system_locale()))
}

/// Compare two pieces of text the way the track list orders them.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    collator().compare(a, b)
}

/// A sorted copy. The sort is stable: rows that compare equal keep their order.
pub fn sort_tracks(tracks: &[Track], config: SortConfig) -> Vec<Track> {
    let mut sorted = tracks.to_vec();
    sorted.sort_by(|a, b| {
        let ordering = match config.column {
            SortColumn::Title => natural_cmp(&a.title, &b.title),
            SortColumn::Artist => natural_cmp(&a.artist, &b.artist),
            SortColumn::Album => natural_cmp(&a.album, &b.album),
            SortColumn::PlayCount => a.play_count.cmp(&b.play_count),
            SortColumn::DurationSecs => a.duration_secs.total_cmp(&b.duration_secs),
        };
        match config.direction {
            SortDirection::Asc => ordering,
            SortDirection::Desc => ordering.reverse(),
        }
    });
    sorted
}

/// Clicking a header: the same column flips direction, another starts ascending.
pub fn toggle_sort(current: SortConfig, column: SortColumn) -> SortConfig {
    let direction = if current.column == column && current.direction == SortDirection::Asc {
        SortDirection::Desc
    } else {
        SortDirection::Asc
    };
    SortConfig { column, direction }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::format::test_track;

    fn titles(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn natural_order_ignores_case_and_reads_numbers() {
        assert_eq!(natural_cmp("apple", "Banana"), Ordering::Less);
        assert_eq!(natural_cmp("Track 2", "track 10"), Ordering::Less);
        assert_eq!(natural_cmp("a007", "a7"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "ab"), Ordering::Less);
        assert_eq!(natural_cmp("", ""), Ordering::Equal);
    }

    #[test]
    fn accents_do_not_split_a_letter() {
        let en = collator_for("en".parse().unwrap());
        assert_eq!(en.compare("Édith", "edith"), Ordering::Equal);
        assert_eq!(en.compare("Zebra", "Édith"), Ordering::Greater);
    }

    #[test]
    fn the_language_decides_the_alphabet() {
        // Swedish puts ä after z; English files it under a.
        let sv = collator_for("sv".parse().unwrap());
        let en = collator_for("en".parse().unwrap());
        assert_eq!(sv.compare("ä", "z"), Ordering::Greater);
        assert_eq!(en.compare("ä", "z"), Ordering::Less);
    }

    #[test]
    fn an_unknown_language_still_sorts() {
        let odd = collator_for("xx-ZZ".parse().unwrap());
        assert_eq!(odd.compare("a", "b"), Ordering::Less);
    }

    #[test]
    fn sorts_text_columns_both_ways() {
        let tracks = [test_track(1, "b"), test_track(2, "A"), test_track(3, "c")];
        let asc = sort_tracks(&tracks, SortConfig::default());
        assert_eq!(titles(&asc), ["A", "b", "c"]);
        let desc = sort_tracks(
            &tracks,
            SortConfig {
                column: SortColumn::Title,
                direction: SortDirection::Desc,
            },
        );
        assert_eq!(titles(&desc), ["c", "b", "A"]);
    }

    #[test]
    fn sorts_numeric_columns_by_value() {
        let mut a = test_track(1, "a");
        a.play_count = 10;
        a.duration_secs = 60.0;
        let mut b = test_track(2, "b");
        b.play_count = 9;
        b.duration_secs = 200.5;
        let by_plays = sort_tracks(
            &[a.clone(), b.clone()],
            SortConfig {
                column: SortColumn::PlayCount,
                direction: SortDirection::Asc,
            },
        );
        assert_eq!(titles(&by_plays), ["b", "a"]);
        let by_duration = sort_tracks(
            &[a, b],
            SortConfig {
                column: SortColumn::DurationSecs,
                direction: SortDirection::Desc,
            },
        );
        assert_eq!(titles(&by_duration), ["b", "a"]);
    }

    #[test]
    fn header_click_flips_then_switches_column() {
        let start = SortConfig::default();
        let flipped = toggle_sort(start, SortColumn::Title);
        assert_eq!(flipped.direction, SortDirection::Desc);
        assert_eq!(
            toggle_sort(flipped, SortColumn::Title).direction,
            SortDirection::Asc
        );
        let other = toggle_sort(flipped, SortColumn::Album);
        assert_eq!(
            (other.column, other.direction),
            (SortColumn::Album, SortDirection::Asc)
        );
    }
}
