//! Everything the UI can ask of the non-UI side: the database, the audio
//! player, the folder watcher. One `Backend` lives for the whole run.
//!
//! Methods that touch the database or the disk block; the UI calls them from
//! a background task. The playback methods only take the short player lock
//! and are called directly, so a play followed by a queue-next keeps its order.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;

use crate::audio::{AudioPlayer, SharedPlayer};
use crate::error::AppError;
use crate::events::{BackendEvent, EventSink};
use crate::lock::LockRecover;
use crate::metadata::{lyrics_online, reader, writer};
use crate::models::browse::{AlbumSummary, ArtistSummary};
use crate::models::player_state::PlayerState;
use crate::models::playlist::Playlist;
use crate::models::track::{ImportResult, Track, TrackDetails};
use crate::models::watched_folder::WatchedFolder;
use crate::scanner::folder_scanner;
use crate::scanner::watcher::{FolderWatcher, PendingWatcherError};
use crate::service::library::{
    BatchTrashResult, import_audio_files, reconcile_folder, remove_tracks_batch, trash_tracks_batch,
};
use crate::storage::{db, library_repo, playlist_repo};

pub struct Backend {
    db: Arc<Mutex<Connection>>,
    player: SharedPlayer,
    watcher: Mutex<Option<FolderWatcher>>,
    pending_watcher_error: PendingWatcherError,
    data_dir: PathBuf,
    shutdown: Arc<AtomicBool>,
}

impl Backend {
    /// Open the database, the audio device and the folder watcher, and start
    /// the player polling thread. Only a database that cannot be opened is
    /// an error: without an audio device or a watcher the app still starts.
    pub fn start(data_dir: &Path, sink: EventSink) -> Result<Arc<Self>, AppError> {
        let conn = db::init_db(data_dir)?;
        let db = Arc::new(Mutex::new(conn));

        let pending_watcher_error = PendingWatcherError::default();
        let watcher = init_watcher(&db, data_dir, &sink, &pending_watcher_error);

        // No output device must not keep the app from starting: the device
        // is opened again on the next play.
        let player = AudioPlayer::new().unwrap_or_else(|e| {
            log::warn!("audio output unavailable at startup: {e}");
            AudioPlayer::without_device()
        });
        let player = SharedPlayer::new(Mutex::new(player));

        spawn_library_reconcile(
            Arc::<Mutex<Connection>>::clone(&db),
            data_dir.to_path_buf(),
            Arc::clone(&sink),
        );

        let shutdown = Arc::new(AtomicBool::new(false));
        spawn_player_polling(
            Arc::<AtomicBool>::clone(&shutdown),
            sink,
            Arc::clone(&player),
            Arc::<Mutex<Connection>>::clone(&db),
        );

        Ok(Arc::new(Self {
            db,
            player,
            watcher: Mutex::new(watcher),
            pending_watcher_error,
            data_dir: data_dir.to_path_buf(),
            shutdown,
        }))
    }

    pub fn player(&self) -> &SharedPlayer {
        &self.player
    }

    /// Stop the polling thread. Called once, when the app quits.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }

    // ---- playback (short player lock, no DB) ----

    pub fn play_track(
        &self,
        path: &str,
        track_id: i64,
        duration_secs: f64,
    ) -> Result<(), AppError> {
        let mut p = self.player.lock_recover();
        p.load_and_play(path, duration_secs)?;
        // Keep current_track_id in sync on every play path (gapless
        // transitions set it in transition_to_queued_next; failure paths
        // clear it via stop). The UI relies on it to validate track_ended.
        p.set_current_track_id(Some(track_id));
        Ok(())
    }

    pub fn pause(&self) {
        self.player.lock_recover().pause();
    }

    /// Un-pause. `false` when no track is loaded (see `AudioPlayer::resume`).
    pub fn resume(&self) -> bool {
        self.player.lock_recover().resume()
    }

    pub fn stop(&self) {
        self.player.lock_recover().stop();
    }

    pub fn seek(&self, position_secs: f64) -> Result<(), AppError> {
        if !position_secs.is_finite() || position_secs < 0.0 {
            return Err(AppError::Audio("invalid seek position".to_string()));
        }
        self.player.lock_recover().try_seek(position_secs)
    }

    pub fn set_volume(&self, volume: f32) -> Result<(), AppError> {
        if !volume.is_finite() {
            return Err(AppError::Audio("invalid volume value".to_string()));
        }
        self.player.lock_recover().set_volume(volume);
        Ok(())
    }

    pub fn queue_next_track(
        &self,
        path: &str,
        next_id: i64,
        duration_secs: f64,
    ) -> Result<(), AppError> {
        self.player
            .lock_recover()
            .queue_next(path, next_id, duration_secs)
    }

    pub fn clear_queued_next_track(&self) {
        self.player.lock_recover().clear_queued_next();
    }

    // ---- library ----

    pub fn scan_folder(&self, folder_path: &str) -> Result<ImportResult, AppError> {
        let file_paths = folder_scanner::scan_folder(folder_path)?;
        {
            let conn = self.db.lock_recover();
            library_repo::add_scan_folder(&conn, folder_path)?;
        }
        let result = import_audio_files(&self.db, &self.data_dir, &file_paths);
        if let Some(ref watcher) = *self.watcher.lock_recover() {
            let _ = watcher.watch(folder_path);
        }
        Ok(result)
    }

    /// Import dropped files and folders.
    pub fn import_paths(&self, paths: &[String]) -> ImportResult {
        let mut audio_files: Vec<String> = Vec::new();
        for p in paths {
            let path = Path::new(p);
            if path.is_dir() {
                if let Ok(files) = folder_scanner::scan_folder(p) {
                    audio_files.extend(files);
                }
            } else if folder_scanner::is_supported_audio_file(p) {
                audio_files.push(p.clone());
            }
        }
        import_audio_files(&self.db, &self.data_dir, &audio_files)
    }

    pub fn get_all_tracks(&self) -> Result<Vec<Track>, AppError> {
        library_repo::get_all_tracks(&self.db.lock_recover())
    }

    pub fn trash_tracks(&self, ids: &[i64]) -> Result<BatchTrashResult, AppError> {
        trash_tracks_batch(&self.db, ids)
    }

    pub fn remove_tracks(&self, ids: &[i64]) -> Result<BatchTrashResult, AppError> {
        remove_tracks_batch(&self.db, ids)
    }

    pub fn get_track_details(&self, id: i64) -> Result<TrackDetails, AppError> {
        let track = self.track_by_id(id)?;
        // File I/O (tag parsing) runs without the DB lock held.
        reader::read_track_details(&track.file_path, &track)
    }

    pub fn update_track_metadata(
        &self,
        id: i64,
        title: &str,
        artist: &str,
        album: &str,
    ) -> Result<Track, AppError> {
        let track = self.track_by_id(id)?;

        // The tag rewrite can shift the whole audio payload (seconds on large
        // files), so it must run without the DB lock held.
        writer::write_metadata(&track.file_path, Some(title), Some(artist), Some(album))?;

        let conn = self.db.lock_recover();
        // The file tags above are already written; a DB failure here leaves
        // the two stores inconsistent, so the error must say what happened.
        library_repo::update_track_metadata(&conn, id, title, artist, album).map_err(|e| {
            AppError::Generic(format!(
                "File tags were updated, but syncing the library database failed \
                 (rescan the folder to recover): {e}"
            ))
        })?;

        library_repo::get_track_by_id(&conn, id)?
            .ok_or_else(|| AppError::Generic(format!("Track {id} not found after update")))
    }

    pub fn get_track_lyrics(&self, id: i64) -> Result<Option<String>, AppError> {
        let track = self.track_by_id(id)?;
        // File I/O (sidecar read, tag parsing) runs without the DB lock held.
        Ok(reader::read_lyrics(&track.file_path))
    }

    /// User-triggered online lyrics lookup (LRCLIB). Synced hits are cached
    /// as a sidecar `.lrc`; the network call and file I/O run without the DB
    /// lock held.
    pub fn fetch_lyrics_online(&self, id: i64) -> Result<Option<String>, AppError> {
        let track = self.track_by_id(id)?;
        // "Unknown Artist" is the reader's placeholder for a missing tag — an
        // LRCLIB query built from it can only mismatch.
        if track.artist.trim().is_empty() || track.artist == "Unknown Artist" {
            return Err(AppError::Generic(
                "track has no artist tag; cannot search online".into(),
            ));
        }
        match lyrics_online::fetch(
            &track.artist,
            &track.title,
            &track.album,
            track.duration_secs,
        )? {
            Some(lyrics_online::FetchedLyrics::Synced(text)) => {
                lyrics_online::save_sidecar_if_absent(&track.file_path, &text);
                Ok(Some(text))
            }
            Some(lyrics_online::FetchedLyrics::Plain(text)) => Ok(Some(text)),
            None => Ok(None),
        }
    }

    pub fn get_all_artists(&self) -> Result<Vec<ArtistSummary>, AppError> {
        library_repo::get_all_artists(&self.db.lock_recover())
    }

    pub fn get_all_albums(&self) -> Result<Vec<AlbumSummary>, AppError> {
        library_repo::get_all_albums(&self.db.lock_recover())
    }

    pub fn get_tracks_by_artist(&self, artist: &str) -> Result<Vec<Track>, AppError> {
        library_repo::get_tracks_by_artist(&self.db.lock_recover(), artist)
    }

    pub fn get_tracks_by_album(&self, album: &str, artist: &str) -> Result<Vec<Track>, AppError> {
        library_repo::get_tracks_by_album(&self.db.lock_recover(), album, artist)
    }

    pub fn get_most_played_tracks(&self, limit: i64) -> Result<Vec<Track>, AppError> {
        library_repo::get_most_played_tracks(&self.db.lock_recover(), limit)
    }

    /// The latest folder watcher error not yet shown to the user, if any.
    /// The UI calls this once it handles `WatcherError` events, to catch
    /// errors raised before that (while the saved folders were first watched).
    pub fn take_watcher_error(&self) -> Option<String> {
        self.pending_watcher_error.take()
    }

    pub fn stop_watching(&self, folder: &str) -> Result<(), AppError> {
        {
            let conn = self.db.lock_recover();
            library_repo::remove_scan_folder(&conn, folder)?;
        }
        if let Some(ref watcher) = *self.watcher.lock_recover() {
            watcher.unwatch(folder)?;
        }
        Ok(())
    }

    pub fn get_watched_folders(&self) -> Result<Vec<WatchedFolder>, AppError> {
        let folders = library_repo::get_all_scan_folders(&self.db.lock_recover())?;
        Ok(folders.into_iter().map(WatchedFolder::from_path).collect())
    }

    // ---- playlists ----

    pub fn create_playlist(&self, name: &str) -> Result<i64, AppError> {
        let trimmed = non_empty_name(name)?;
        playlist_repo::create_playlist(&self.db.lock_recover(), trimmed)
    }

    pub fn rename_playlist(&self, id: i64, new_name: &str) -> Result<(), AppError> {
        let trimmed = non_empty_name(new_name)?;
        playlist_repo::rename_playlist(&self.db.lock_recover(), id, trimmed)
    }

    pub fn get_all_playlists(&self) -> Result<Vec<Playlist>, AppError> {
        playlist_repo::get_all_playlists(&self.db.lock_recover())
    }

    pub fn get_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<Track>, AppError> {
        playlist_repo::get_playlist_tracks(&self.db.lock_recover(), playlist_id)
    }

    pub fn batch_add_to_playlist(
        &self,
        playlist_id: i64,
        track_ids: &[i64],
    ) -> Result<(), AppError> {
        playlist_repo::batch_add_to_playlist(&self.db.lock_recover(), playlist_id, track_ids)
    }

    pub fn batch_remove_from_playlist(
        &self,
        playlist_id: i64,
        track_ids: &[i64],
    ) -> Result<(), AppError> {
        playlist_repo::batch_remove_from_playlist(&self.db.lock_recover(), playlist_id, track_ids)
    }

    pub fn reorder_playlist(&self, playlist_id: i64, track_ids: &[i64]) -> Result<(), AppError> {
        playlist_repo::reorder_playlist(&self.db.lock_recover(), playlist_id, track_ids)
    }

    pub fn reorder_playlists(&self, playlist_ids: &[i64]) -> Result<(), AppError> {
        playlist_repo::reorder_playlists(&self.db.lock_recover(), playlist_ids)
    }

    pub fn delete_playlist(&self, id: i64) -> Result<(), AppError> {
        playlist_repo::delete_playlist(&self.db.lock_recover(), id)
    }

    pub fn save_playback_position(
        &self,
        playlist_id: i64,
        track_id: i64,
        secs: f64,
    ) -> Result<(), AppError> {
        playlist_repo::save_playback_position(&self.db.lock_recover(), playlist_id, track_id, secs)
    }

    pub fn get_last_playback_position(
        &self,
        playlist_id: i64,
    ) -> Result<(Option<i64>, Option<f64>), AppError> {
        playlist_repo::get_last_playback_position(&self.db.lock_recover(), playlist_id)
    }

    fn track_by_id(&self, id: i64) -> Result<Track, AppError> {
        let conn = self.db.lock_recover();
        library_repo::get_track_by_id(&conn, id)?
            .ok_or_else(|| AppError::Generic(format!("Track {id} not found")))
    }
}

fn non_empty_name(name: &str) -> Result<&str, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::Generic(
            "Playlist name cannot be empty".to_string(),
        ));
    }
    Ok(trimmed)
}

/// Create the folder watcher and start watching all saved scan folders.
/// Returns `None` when the watcher cannot be created — the app still works,
/// only live library updates are disabled.
fn init_watcher(
    db: &Arc<Mutex<Connection>>,
    data_dir: &Path,
    sink: &EventSink,
    pending_error: &PendingWatcherError,
) -> Option<FolderWatcher> {
    let watcher = match FolderWatcher::new(
        Arc::<Mutex<Connection>>::clone(db),
        data_dir.to_path_buf(),
        Arc::clone(sink),
        pending_error.clone(),
    ) {
        Ok(w) => w,
        Err(e) => {
            log::error!("folder watcher unavailable, live library updates disabled: {e}");
            pending_error.set(e.to_string());
            return None;
        }
    };

    match library_repo::get_all_scan_folders(&db.lock_recover()) {
        Ok(folders) => {
            for folder in folders {
                if let Err(e) = watcher.watch(&folder) {
                    log::warn!("failed to watch folder {folder}: {e}");
                }
            }
        }
        Err(e) => log::error!("failed to load scan folders for watching: {e}"),
    }

    Some(watcher)
}

/// Catch up, in the background, on what changed in the library folders
/// while the app was not running (see `reconcile_folder`). The watcher is
/// already running by now, so nothing falls between the two.
fn spawn_library_reconcile(db: Arc<Mutex<Connection>>, data_dir: PathBuf, sink: EventSink) {
    std::thread::spawn(move || {
        let folders = match library_repo::get_all_scan_folders(&db.lock_recover()) {
            Ok(folders) => folders,
            Err(e) => {
                log::error!("failed to load scan folders for the startup check: {e}");
                return;
            }
        };
        for folder in folders {
            let result = reconcile_folder(&db, &data_dir, &folder);
            if result.added == 0 && result.removed_ids.is_empty() {
                continue;
            }
            log::info!(
                "startup check of {folder}: {} added, {} removed",
                result.added,
                result.removed_ids.len()
            );
            sink(BackendEvent::LibraryChanged);
            if !result.removed_ids.is_empty() {
                sink(BackendEvent::TracksRemoved(result.removed_ids));
            }
        }
    });
}

/// One poll of the player: detect a gapless transition or the end of the
/// track, and describe the player as it is now.
///
/// At most one of the two per poll. A queued track shorter than the polling
/// interval has started and finished by the time it is first seen; its end
/// is left for the next poll, so each snapshot carries one event and one
/// completion — the model acts on one event per snapshot, and the play
/// count is credited from `last_completed_track_id` alone.
pub fn poll_player(p: &mut AudioPlayer) -> PlayerState {
    let transitioned = p.check_gapless_transition();
    let ended = !transitioned && p.has_track_ended();
    if ended {
        p.acknowledge_track_ended();
    }
    PlayerState {
        is_playing: p.is_playing(),
        current_track_id: p.get_current_track_id(),
        position_secs: p.get_pos(),
        duration_secs: p.get_duration(),
        volume: p.get_volume(),
        track_ended: ended,
        gapless_queued: p.is_gapless_queued(),
        gapless_transitioned: transitioned,
        completion_seq: p.completion_seq(),
        last_completed_track_id: p.last_completed_track_id(),
    }
}

fn spawn_player_polling(
    shutdown: Arc<AtomicBool>,
    sink: EventSink,
    player: SharedPlayer,
    db: Arc<Mutex<Connection>>,
) {
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        let mut media_session =
            crate::media_controls::MediaSession::start(Arc::clone(&sink), Arc::clone(&player));

        // Play counts are credited here, not in the UI: completion detection
        // (check_gapless_transition / acknowledge_track_ended) and crediting
        // happen in this one thread, so exactly-once holds by construction.
        // The DB write lands before the event is sent, so the event
        // announcing a completion never races ahead of the row it describes.
        let mut credited_seq: u64 = 0;
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let (state, taken_at) = {
                let mut p = player.lock_recover();
                let state = poll_player(&mut p);
                // Stamped under the lock: a snapshot taken before a manual
                // track change must read as older than that change.
                (state, std::time::Instant::now())
            };
            // DB write outside the player lock — lock scopes stay disjoint.
            // `poll_player` records at most one completion per poll, so
            // crediting last_completed_track_id per seq advance covers
            // every completion.
            if state.completion_seq > credited_seq {
                credited_seq = state.completion_seq;
                if let Some(id) = state.last_completed_track_id {
                    let conn = db.lock_recover();
                    if let Err(e) = library_repo::increment_play_count(&conn, id) {
                        log::error!("failed to credit play count for track {id}: {e}");
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if let Some(session) = media_session.as_mut() {
                session.update(&state, &db);
            }
            sink(BackendEvent::PlayerState(state, taken_at));
        }
    });
}
