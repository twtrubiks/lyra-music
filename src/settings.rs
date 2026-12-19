//! Interface settings kept between runs, in `settings.json` in the data directory.
//!
//! A missing or unreadable file means defaults; a value that is out of range
//! is repaired on load, so the rest of the app never sees a bad one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::{self, Locale};
use crate::logic::columns::{self, COLUMN_COUNT};
use crate::logic::sorting::SortConfig;

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` follows the system language.
    pub locale: Option<Locale>,
    pub sort: SortConfig,
    pub column_widths: [f32; COLUMN_COUNT],
    pub column_visibility: [bool; COLUMN_COUNT],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            locale: None,
            sort: SortConfig::default(),
            column_widths: columns::DEFAULT_WIDTHS,
            column_visibility: columns::ALL_VISIBLE,
        }
    }
}

impl Settings {
    /// The language to show: the saved choice, else the system's.
    #[must_use]
    pub fn effective_locale(&self) -> Locale {
        self.locale
            .unwrap_or_else(|| i18n::detect_locale(&i18n::system_languages()))
    }

    fn sanitized(mut self) -> Self {
        self.column_widths = columns::sanitize_widths(self.column_widths);
        self.column_visibility = columns::sanitize_visibility(self.column_visibility);
        self
    }
}

fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Read the settings; anything wrong with the file yields the defaults.
#[must_use]
pub fn load(data_dir: &Path) -> Settings {
    let path = file_path(data_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Settings::default();
    };
    match serde_json::from_str::<Settings>(&raw) {
        Ok(settings) => settings.sanitized(),
        Err(err) => {
            log::warn!("Ignoring unreadable {}: {err}", path.display());
            Settings::default()
        }
    }
}

/// Write the settings through a temporary file, so a crash cannot leave half a file.
///
/// # Errors
/// When the file cannot be written or moved into place.
pub fn save(data_dir: &Path, settings: &Settings) -> std::io::Result<()> {
    let path = file_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Settings::default());
    }

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.locale = Some(Locale::ZhTw);
        settings.column_visibility[2] = false;
        save(dir.path(), &settings).unwrap();
        assert_eq!(load(dir.path()), settings);
    }

    #[test]
    fn corrupt_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE_NAME), "{not json").unwrap();
        assert_eq!(load(dir.path()), Settings::default());
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE_NAME),
            r#"{"future": 1, "locale": "zh-TW"}"#,
        )
        .unwrap();
        let loaded = load(dir.path());
        assert_eq!(loaded.locale, Some(Locale::ZhTw));
        assert_eq!(loaded.column_widths, columns::DEFAULT_WIDTHS);
    }

    #[test]
    fn title_column_cannot_be_hidden() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE_NAME),
            r#"{"column_visibility": [false, false, true, true, true]}"#,
        )
        .unwrap();
        assert!(load(dir.path()).column_visibility[columns::TITLE_COLUMN]);
    }
}
