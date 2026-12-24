use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::error::AppError;

const SUPPORTED_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac"];

/// Check whether a file path has a supported audio extension.
pub fn is_supported_audio_file(file_path: &str) -> bool {
    let path = Path::new(file_path);
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| SUPPORTED_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

/// What is at a path right now.
#[derive(Debug, PartialEq, Eq)]
pub enum PathState {
    File,
    Dir,
    /// Neither a file nor a directory (socket, device, ...).
    Other,
    Missing,
    /// The path could not be examined (permission denied, I/O error). It may
    /// well still be there, so it must never be treated as deleted.
    Unreadable,
}

pub fn path_state(path: &Path) -> PathState {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => PathState::File,
        Ok(meta) if meta.is_dir() => PathState::Dir,
        Ok(_) => PathState::Other,
        // NotADirectory: a parent was replaced by a file, so the path is gone.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            PathState::Missing
        }
        Err(_) => PathState::Unreadable,
    }
}

/// Whether `path` is a trash directory or lies inside one. What is in the
/// trash was deleted by the user: it is not part of the library, even when
/// the trash sits inside a library folder — which it does when the folder
/// is its own mount point (`$topdir/.Trash-$uid` or `$topdir/.Trash/$uid`
/// in the freedesktop.org trash specification), or is the home directory
/// (`~/.local/share/Trash`).
pub fn is_in_trash(path: &Path) -> bool {
    path.ancestors().any(is_trash_dir)
}

fn is_trash_dir(dir: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name == ".Trash"
        || name.starts_with(".Trash-")
        || (name == "Trash" && dir.parent().is_some_and(|p| p.ends_with(".local/share")))
}

/// Recursively collect supported audio files under `folder_path`, following
/// symlinks. A directory reachable through more than one path is scanned
/// only the first time it is met — but the visited set lives in this call
/// alone, so two separate scans (e.g. a folder and a symlink to it added as
/// two library sources) still yield the same files under different paths.
/// Trash directories are skipped (see `is_in_trash`).
pub fn scan_folder(folder_path: &str) -> Result<Vec<String>, AppError> {
    let root = Path::new(folder_path);
    if !root.is_dir() {
        return Err(AppError::Generic(format!(
            "Path is not a directory: {folder_path}"
        )));
    }

    let mut audio_files = Vec::new();
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

    let mut walker = WalkDir::new(root).follow_links(true).into_iter();
    while let Some(entry_result) = walker.next() {
        let entry = match entry_result {
            Ok(e) => e,
            Err(e) => {
                log::warn!("skipping entry during scan: {e}");
                continue;
            }
        };

        let path = entry.path();

        // Checked on entries below the root only: a root the user picked is
        // scanned whatever it is called.
        if entry.depth() > 0 && path.is_dir() && is_trash_dir(path) {
            walker.skip_current_dir();
            continue;
        }

        if path.is_dir() {
            match path.canonicalize() {
                Ok(canonical) => {
                    if !visited_dirs.insert(canonical) {
                        log::warn!(
                            "skipping already-visited directory (possible symlink cycle): {}",
                            path.display()
                        );
                        // `continue` alone would still descend into it — the
                        // same files would be imported again under this path.
                        walker.skip_current_dir();
                        continue;
                    }
                }
                Err(e) => {
                    log::warn!("failed to canonicalize {}: {e}", path.display());
                    continue;
                }
            }
        }

        if path.is_file()
            && let Some(ext) = path.extension().and_then(|e| e.to_str())
            && SUPPORTED_EXTENSIONS.contains(&ext.to_lowercase().as_str())
            && let Some(abs) = path.to_str()
        {
            audio_files.push(abs.to_string());
        }
    }

    Ok(audio_files)
}
