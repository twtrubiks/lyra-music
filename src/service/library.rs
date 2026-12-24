use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde::Serialize;

use crate::error::AppError;
use crate::lock::LockRecover;
use crate::metadata::reader;
use crate::models::track::{FailedFile, ImportResult, Track};
use crate::scanner::folder_scanner::{self, PathState};
use crate::storage::library_repo;

#[derive(Serialize)]
pub struct BatchTrashResult {
    pub succeeded_ids: Vec<i64>,
    pub failed: Vec<BatchTrashFailure>,
}

#[derive(Serialize)]
pub struct BatchTrashFailure {
    pub id: i64,
    pub error: String,
}

/// Files per import chunk. Bounds both how long the DB lock is held per
/// chunk and how many extracted cover images sit in memory at once.
const IMPORT_CHUNK_SIZE: usize = 32;

struct PreparedFile {
    track: Track,
    cover: Option<(Vec<u8>, String)>,
}

/// Read metadata and cover art for one file. Pure file I/O — must be called
/// without the DB lock held.
fn read_audio_file(file_path: &str) -> Result<PreparedFile, FailedFile> {
    match reader::read_metadata(file_path) {
        Ok(track) => Ok(PreparedFile {
            cover: reader::extract_cover_art_bytes(file_path),
            track,
        }),
        Err(e) => {
            log::warn!("Failed to read metadata for {file_path}: {e}");
            Err(FailedFile {
                file_path: file_path.to_string(),
                error: e.to_string(),
            })
        }
    }
}

/// Insert one prepared chunk: a short lock/transaction to insert the rows,
/// cover files written with the lock released (the file name needs the row
/// id, so they cannot be written beforehand), then a second short
/// lock/transaction to record the cover paths. A cover that fails to save
/// or record is logged and its track returned without one — the rows are
/// already committed, so failing the chunk would misreport the import.
fn insert_chunk(
    db: &Arc<Mutex<Connection>>,
    app_data_dir: &std::path::Path,
    prepared: &[PreparedFile],
) -> Result<Vec<Track>, AppError> {
    let mut inserted = {
        let conn = db.lock_recover();
        let tx = conn.unchecked_transaction()?;
        let mut inserted = Vec::with_capacity(prepared.len());
        for p in prepared {
            let mut track = p.track.clone();
            track.id = library_repo::insert_track(&tx, &track)?;
            track.cover_art = None;
            inserted.push(track);
        }
        tx.commit()?;
        inserted
    };

    // File I/O without the DB lock. `inserted` is index-aligned with `prepared`.
    let saved_covers: Vec<(usize, String)> = prepared
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let (data, mime) = p.cover.as_ref()?;
            let id = inserted[i].id;
            match reader::save_cover_art(app_data_dir, id, data, mime) {
                Ok(path) => Some((i, path)),
                Err(e) => {
                    log::warn!("failed to save cover art for track {id}: {e}");
                    None
                }
            }
        })
        .collect();

    if !saved_covers.is_empty() {
        match record_cover_paths(db, &inserted, &saved_covers) {
            Ok(()) => {
                for (i, path) in saved_covers {
                    inserted[i].cover_art_path = Some(path);
                }
            }
            Err(e) => log::warn!(
                "failed to record cover art paths for {} tracks: {e}",
                saved_covers.len()
            ),
        }
    }

    Ok(inserted)
}

fn record_cover_paths(
    db: &Arc<Mutex<Connection>>,
    inserted: &[Track],
    saved_covers: &[(usize, String)],
) -> Result<(), AppError> {
    let conn = db.lock_recover();
    let tx = conn.unchecked_transaction()?;
    for (i, path) in saved_covers {
        library_repo::update_cover_art_path(&tx, inserted[*i].id, path)?;
    }
    tx.commit()?;
    Ok(())
}

/// Import audio files into the library in chunks: the expensive file I/O
/// (metadata parsing, cover extraction) runs without the DB lock so the
/// watcher and other DB commands stay responsive during large scans; the
/// lock is taken only briefly per chunk to insert. Playback commands never
/// touch the DB lock, and every DB/file-I/O command is `(async)` so none of
/// this work occupies the main thread. Each chunk commits its own
/// transaction — `insert_track` upserts on `file_path`, so an aborted import
/// can simply be re-run. A chunk whose transaction fails is reported through
/// `failed_files` instead of aborting: earlier chunks are already committed,
/// and returning an error would tell the frontend the whole import failed
/// while the library has in fact grown.
pub fn import_audio_files(
    db: &Arc<Mutex<Connection>>,
    app_data_dir: &std::path::Path,
    file_paths: &[String],
) -> ImportResult {
    let mut tracks = Vec::new();
    let mut failed_files = Vec::new();

    for chunk in file_paths.chunks(IMPORT_CHUNK_SIZE) {
        let mut prepared = Vec::with_capacity(chunk.len());
        for path in chunk {
            match read_audio_file(path) {
                Ok(p) => prepared.push(p),
                Err(failed) => failed_files.push(failed),
            }
        }
        if prepared.is_empty() {
            continue;
        }

        match insert_chunk(db, app_data_dir, &prepared) {
            Ok(inserted) => tracks.extend(inserted),
            Err(e) => {
                log::error!("Import chunk failed, {} files skipped: {e}", prepared.len());
                failed_files.extend(prepared.into_iter().map(|p| FailedFile {
                    file_path: p.track.file_path,
                    error: format!("database error: {e}"),
                }));
            }
        }
    }

    ImportResult {
        tracks,
        failed_files,
    }
}

/// What `reconcile_folder` changed.
#[derive(Debug, Default)]
pub struct ReconcileResult {
    /// Number of files imported.
    pub added: usize,
    /// Ids of the tracks whose rows were removed.
    pub removed_ids: Vec<i64>,
}

/// Bring the library in line with what is in the library folder `folder`
/// now. The watcher only sees changes made while the app runs; this catches
/// up on the rest: files that appeared are imported, and rows whose file is
/// gone are removed. Files already in the library are not parsed again.
///
/// Rows are removed only on proof. A folder that is missing, or holds no
/// audio file at all, is taken for a drive that is not mounted (a mount
/// point is an empty directory then) and nothing is removed; neither is a
/// track whose file merely cannot be reached. A drive mounted on a
/// directory inside the folder is not recognised: while it is not mounted
/// its tracks are missing like any deleted file, and are removed. The one
/// other removal is a
/// track inside a trash directory, which a scan no longer lists.
///
/// File I/O runs without the DB lock, like `import_audio_files`.
pub fn reconcile_folder(
    db: &Arc<Mutex<Connection>>,
    app_data_dir: &std::path::Path,
    folder: &str,
) -> ReconcileResult {
    let on_disk = match folder_scanner::scan_folder(folder) {
        Ok(files) => files,
        Err(e) => {
            log::info!("library folder not checked at startup: {e}");
            return ReconcileResult::default();
        }
    };
    let tracked = match library_repo::get_tracks_by_prefix(&db.lock_recover(), folder) {
        Ok(tracked) => tracked,
        Err(e) => {
            log::warn!("failed to list the tracks under {folder}: {e}");
            return ReconcileResult::default();
        }
    };

    let known: HashSet<&str> = tracked.iter().map(|(_, path, _)| path.as_str()).collect();
    let new_files: Vec<String> = on_disk
        .iter()
        .filter(|path| !known.contains(path.as_str()))
        .cloned()
        .collect();
    let added = if new_files.is_empty() {
        0
    } else {
        import_audio_files(db, app_data_dir, &new_files)
            .tracks
            .len()
    };

    let removed_ids = if on_disk.is_empty() {
        if !tracked.is_empty() {
            log::warn!(
                "{folder} holds no audio files; its {} tracks are kept in case it is not mounted",
                tracked.len()
            );
        }
        Vec::new()
    } else {
        remove_vanished(db, folder, &tracked)
    };

    ReconcileResult { added, removed_ids }
}

/// Remove the rows among `tracked` whose file is gone for certain, or sits
/// in a trash directory inside `folder`. Returns their ids.
fn remove_vanished(
    db: &Arc<Mutex<Connection>>,
    folder: &str,
    tracked: &[(i64, String, Option<String>)],
) -> Vec<i64> {
    let root = std::path::Path::new(folder);
    let vanished: Vec<&(i64, String, Option<String>)> = tracked
        .iter()
        .filter(|(_, path, _)| {
            let path = std::path::Path::new(path);
            let in_trash = path
                .strip_prefix(root)
                .is_ok_and(folder_scanner::is_in_trash);
            in_trash || folder_scanner::path_state(path) == PathState::Missing
        })
        .collect();
    if vanished.is_empty() {
        return Vec::new();
    }
    let ids: Vec<i64> = vanished.iter().map(|(id, _, _)| *id).collect();
    if let Err(e) = library_repo::delete_tracks(&db.lock_recover(), &ids) {
        log::warn!("failed to remove the tracks missing from {folder}: {e}");
        return Vec::new();
    }
    for (_, _, cover_path) in vanished {
        if let Some(cover_path) = cover_path {
            reader::remove_cover_art_file(cover_path);
        }
    }
    ids
}

/// Move files to the OS trash and delete their rows. Short lock to fetch
/// the rows, trash + cover cleanup with the lock released — a
/// cross-filesystem trash is a copy + delete that can take seconds — then a
/// short lock to delete the rows that were actually trashed. Failures are
/// aggregated per id so the frontend rolls back only those tracks.
pub fn trash_tracks_batch(
    db: &Arc<Mutex<Connection>>,
    ids: &[i64],
) -> Result<BatchTrashResult, AppError> {
    let tracks = {
        let conn = db.lock_recover();
        library_repo::get_tracks_by_ids(&conn, ids)?
    };

    let mut succeeded_ids = Vec::new();
    let mut failed = Vec::new();

    for track in &tracks {
        match trash::delete(&track.file_path) {
            Ok(()) => {
                if let Some(ref cover_path) = track.cover_art_path {
                    reader::remove_cover_art_file(cover_path);
                }
                succeeded_ids.push(track.id);
            }
            Err(e) => {
                failed.push(BatchTrashFailure {
                    id: track.id,
                    error: format!("Failed to trash file: {e}"),
                });
            }
        }
    }

    let found_ids: std::collections::HashSet<i64> = tracks.iter().map(|t| t.id).collect();
    failed.extend(not_found_failures(ids, &found_ids));

    if !succeeded_ids.is_empty() {
        let conn = db.lock_recover();
        library_repo::delete_tracks(&conn, &succeeded_ids)?;
    }

    Ok(BatchTrashResult {
        succeeded_ids,
        failed,
    })
}

/// Delete rows and their cached covers, leaving the audio files alone.
/// Short lock to fetch + delete, cover file cleanup with the lock released.
pub fn remove_tracks_batch(
    db: &Arc<Mutex<Connection>>,
    ids: &[i64],
) -> Result<BatchTrashResult, AppError> {
    let tracks = {
        let conn = db.lock_recover();
        let tracks = library_repo::get_tracks_by_ids(&conn, ids)?;
        let found: Vec<i64> = tracks.iter().map(|t| t.id).collect();
        library_repo::delete_tracks(&conn, &found)?;
        tracks
    };

    let found_ids: std::collections::HashSet<i64> = tracks.iter().map(|t| t.id).collect();
    let succeeded_ids: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| found_ids.contains(id))
        .collect();
    let failed: Vec<BatchTrashFailure> = not_found_failures(ids, &found_ids).collect();

    for track in &tracks {
        if let Some(ref cover_path) = track.cover_art_path {
            reader::remove_cover_art_file(cover_path);
        }
    }

    Ok(BatchTrashResult {
        succeeded_ids,
        failed,
    })
}

fn not_found_failures<'a>(
    ids: &'a [i64],
    found_ids: &'a std::collections::HashSet<i64>,
) -> impl Iterator<Item = BatchTrashFailure> + 'a {
    ids.iter()
        .filter(move |id| !found_ids.contains(id))
        .map(|&id| BatchTrashFailure {
            id,
            error: format!("Track {id} not found"),
        })
}
