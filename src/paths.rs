//! Where the app keeps its files.

use std::path::PathBuf;

/// Same directory the Tauri version used (its bundle identifier), so an
/// existing library, covers and logs carry over.
const APP_DIR: &str = "com.lyra.music";

/// Overrides the data directory. For development and tests, so they never
/// touch the real library.
pub const DATA_DIR_ENV: &str = "LYRA_DATA_DIR";

/// Directory of the database, cover cache, settings and logs.
/// `None` when the platform has no data directory (no `$HOME`).
pub fn data_dir() -> Option<PathBuf> {
    match std::env::var_os(DATA_DIR_ENV) {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => dirs::data_dir().map(|dir| dir.join(APP_DIR)),
    }
}
