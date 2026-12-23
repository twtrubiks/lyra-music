use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RemoveKind, RenameMode};
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::Connection;

use crate::error::AppError;
use crate::events::{BackendEvent, EventSink};
use crate::lock::LockRecover;
use crate::metadata::reader;
use crate::scanner::folder_scanner;
use crate::service::library::import_audio_files;
use crate::storage::library_repo;

enum WatcherCommand {
    Watch(String),
    Unwatch(String),
    Shutdown,
}

/// What the notify callback hands to the watcher thread.
enum WatcherSignal {
    Event(notify::Event),
    Error(String),
}

/// Message reported when the OS dropped events (see `to_signal`).
const MISSED_EVENTS: &str = "the event queue overflowed and some changes were missed";

/// Turn what notify hands the callback into a signal. A queue overflow
/// arrives as an ordinary event flagged "rescan" (inotify `Q_OVERFLOW`), not
/// as an `Err` — events were lost, so it is reported as an error.
fn to_signal(res: Result<notify::Event, notify::Error>) -> WatcherSignal {
    match res {
        Ok(event) if event.need_rescan() => WatcherSignal::Error(MISSED_EVENTS.to_string()),
        Ok(event) => WatcherSignal::Event(event),
        Err(e) => WatcherSignal::Error(e.to_string()),
    }
}

/// The latest watcher error the frontend has not picked up yet. Errors
/// raised while the saved folders are first watched fire before the webview
/// listens for `watcher-error`, so the event alone would lose them; the
/// frontend takes the pending one once it has loaded.
#[derive(Clone, Default)]
pub struct PendingWatcherError(Arc<Mutex<Option<String>>>);

impl PendingWatcherError {
    pub fn set(&self, message: String) {
        *self.0.lock_recover() = Some(message);
    }

    pub fn take(&self) -> Option<String> {
        self.0.lock_recover().take()
    }
}

/// Quiet period after the last event before a batch is processed.
const DEBOUNCE: Duration = Duration::from_secs(2);
/// Upper bound on how long a batch may keep collecting. A steady event
/// stream never goes quiet, so without this the batch grows without bound
/// and the library is not updated until the stream stops.
const MAX_BATCH_AGE: Duration = Duration::from_secs(10);
/// Minimum gap between two `watcher-error` notifications to the frontend.
const ERROR_REPORT_INTERVAL: Duration = Duration::from_secs(60);

fn batch_is_due(first_event: Instant, last_event: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_event) >= DEBOUNCE
        || now.saturating_duration_since(first_event) >= MAX_BATCH_AGE
}

/// Rate limit for reporting watcher errors: a broken watch can fail on
/// every event, and one notification is enough.
#[derive(Default)]
struct ErrorReportLimiter {
    last_reported: Option<Instant>,
}

impl ErrorReportLimiter {
    fn should_report(&mut self, now: Instant) -> bool {
        let due = self
            .last_reported
            .is_none_or(|last| now.saturating_duration_since(last) >= ERROR_REPORT_INTERVAL);
        if due {
            self.last_reported = Some(now);
        }
        due
    }
}

pub struct FolderWatcher {
    cmd_tx: mpsc::Sender<WatcherCommand>,
}

impl FolderWatcher {
    pub fn new(
        db: Arc<Mutex<Connection>>,
        app_data_dir: PathBuf,
        sink: EventSink,
        pending_error: PendingWatcherError,
    ) -> Result<Self, AppError> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WatcherCommand>();
        let (event_tx, event_rx) = mpsc::channel();

        let mut watcher = RecommendedWatcher::new(
            move |res: Result<notify::Event, notify::Error>| {
                let _ = event_tx.send(to_signal(res));
            },
            Config::default(),
        )
        .map_err(|e| AppError::Watcher(format!("Failed to create watcher: {e}")))?;

        let db_clone = Arc::<Mutex<Connection>>::clone(&db);

        std::thread::spawn(move || {
            let mut watched_paths: HashSet<PathBuf> = HashSet::new();
            let mut pending_events: Vec<notify::Event> = Vec::new();
            // (first, last) event times of the pending batch
            let mut batch_times: Option<(Instant, Instant)> = None;
            let mut error_limiter = ErrorReportLimiter::default();

            loop {
                // Check for commands (non-blocking)
                while let Ok(cmd) = cmd_rx.try_recv() {
                    match cmd {
                        WatcherCommand::Watch(path) => {
                            watch_path(&mut watched_paths, &path, |p| {
                                watcher.watch(p, RecursiveMode::Recursive)
                            });
                        }
                        WatcherCommand::Unwatch(path) => {
                            let p = PathBuf::from(&path);
                            if watched_paths.remove(&p) {
                                let _ = watcher.unwatch(&p);
                            }
                        }
                        WatcherCommand::Shutdown => return,
                    }
                }

                // Collect file events (non-blocking)
                while let Ok(signal) = event_rx.try_recv() {
                    match signal {
                        WatcherSignal::Event(event) => {
                            pending_events.push(event);
                            let now = Instant::now();
                            batch_times = Some((batch_times.map_or(now, |(first, _)| first), now));
                        }
                        // A watcher error means changes on disk may have been
                        // missed. Tell the user: otherwise all they see is a
                        // library that silently stopped updating.
                        WatcherSignal::Error(message) => {
                            log::error!("folder watcher error: {message}");
                            pending_error.set(message.clone());
                            if error_limiter.should_report(Instant::now()) {
                                sink(BackendEvent::WatcherError(message));
                            }
                        }
                    }
                }

                // Process debounced events
                if let Some((first, last)) = batch_times
                    && batch_is_due(first, last, Instant::now())
                    && !pending_events.is_empty()
                {
                    let events = std::mem::take(&mut pending_events);
                    batch_times = None;

                    let (changed, removed_track_ids) =
                        process_event_batch(&events, &db_clone, &app_data_dir);

                    if changed {
                        sink(BackendEvent::LibraryChanged);
                    }
                    if !removed_track_ids.is_empty() {
                        sink(BackendEvent::TracksRemoved(removed_track_ids));
                    }
                }

                std::thread::sleep(Duration::from_millis(200));
            }
        });

        Ok(FolderWatcher { cmd_tx })
    }

    pub fn watch(&self, folder_path: &str) -> Result<(), AppError> {
        self.cmd_tx
            .send(WatcherCommand::Watch(folder_path.to_string()))
            .map_err(|e| AppError::Watcher(format!("Failed to send watch command: {e}")))
    }

    pub fn unwatch(&self, folder_path: &str) -> Result<(), AppError> {
        self.cmd_tx
            .send(WatcherCommand::Unwatch(folder_path.to_string()))
            .map_err(|e| AppError::Watcher(format!("Failed to send unwatch command: {e}")))
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WatcherCommand::Shutdown);
    }
}

/// Record `path` as watched only after `watch_fn` succeeds. A failed attempt
/// (e.g. folder on an unmounted USB drive) leaves the path out of
/// `watched_paths`, so a later watch attempt is retried instead of being
/// deduplicated away until restart.
#[allow(clippy::implicit_hasher)]
pub fn watch_path<F>(watched_paths: &mut HashSet<PathBuf>, path: &str, watch_fn: F)
where
    F: FnOnce(&Path) -> Result<(), notify::Error>,
{
    let p = PathBuf::from(path);
    if watched_paths.contains(&p) {
        return;
    }
    match watch_fn(&p) {
        Ok(()) => {
            watched_paths.insert(p);
        }
        Err(e) => log::warn!("Failed to watch {path}: {e}"),
    }
}

/// DB action for a single path in a watcher event.
#[derive(Debug, PartialEq, Eq)]
enum PathAction {
    Import,
    Remove,
    /// A directory appeared: import the audio files in it.
    ImportDir,
    /// A path that may have been a directory is gone: remove what was in it.
    RemoveDir,
    Ignore,
    /// The path could not be examined; nothing is known about it.
    Unreadable,
}

/// What is at a path right now.
#[derive(Debug, PartialEq, Eq)]
enum PathState {
    File,
    Dir,
    /// Neither a file nor a directory (socket, device, ...).
    Other,
    Missing,
    /// The path could not be examined (permission denied, I/O error). It may
    /// well still be there, so it must never be treated as deleted.
    Unreadable,
}

fn path_state(path: &Path) -> PathState {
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

/// Decide what to do with one event path. Events are debounced for two
/// seconds, so the filesystem may have changed since the event fired —
/// always re-check the path's current state instead of trusting the event
/// kind alone (e.g. atomic saves emit Remove for a path that still exists).
///
/// Directories matter too: moving one into or out of the watched tree is a
/// single event for the directory, with none for the files in it.
fn classify_path_event(kind: EventKind, path: &Path) -> PathAction {
    let Some(path_str) = path.to_str() else {
        return PathAction::Ignore;
    };
    if !matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return PathAction::Ignore;
    }
    let is_audio = folder_scanner::is_supported_audio_file(path_str);
    match path_state(path) {
        // What lands in the trash was deleted; it is never imported.
        PathState::Dir | PathState::File if folder_scanner::is_in_trash(path) => PathAction::Ignore,
        PathState::Dir if appeared(kind) => PathAction::ImportDir,
        // A Remove for a file that exists was deleted and recreated (or
        // atomically replaced) within the debounce window — the matching
        // Create/Modify event handles the re-import; deleting here would
        // drop play counts and playlist membership.
        PathState::File if is_audio && !matches!(kind, EventKind::Remove(_)) => PathAction::Import,
        // File moved/trashed/deleted: the row goes.
        PathState::Missing if is_audio => PathAction::Remove,
        PathState::Missing if maybe_dir_vanished(kind) => PathAction::RemoveDir,
        PathState::Unreadable if is_audio => PathAction::Unreadable,
        _ => PathAction::Ignore,
    }
}

/// Whether `kind` reports a path that was not there before: created, or
/// renamed into place.
fn appeared(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    )
}

/// Whether `kind`, for a path that is gone, may be about a directory. A
/// rename does not say what was renamed; a removal does unless the backend
/// could not tell.
fn maybe_dir_vanished(kind: EventKind) -> bool {
    match kind {
        EventKind::Modify(ModifyKind::Name(_)) => true,
        EventKind::Remove(kind) => kind != RemoveKind::File,
        _ => false,
    }
}

/// What one batch of events asks for, from filesystem checks alone.
#[derive(Debug, Default, PartialEq, Eq)]
struct BatchActions {
    import_paths: Vec<String>,
    remove_paths: Vec<String>,
    /// Directories to scan for audio files.
    import_dirs: Vec<String>,
    /// Directories whose tracks are to be removed.
    remove_dirs: Vec<String>,
}

/// Classify a batch's paths. Pure filesystem checks — no DB access. Imports
/// are deduped: a new file fires Create plus several Modify events within
/// one batch, and each duplicate would cost a full metadata parse.
fn collect_batch_actions(events: &[notify::Event]) -> BatchActions {
    let mut actions = BatchActions::default();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut unreadable: Vec<&str> = Vec::new();
    let unmounted: Vec<&Path> = events
        .iter()
        .filter(|event| is_unmount(event))
        .flat_map(|event| event.paths.iter().map(PathBuf::as_path))
        .collect();
    // A directory renamed inside the tree keeps its rows; whether it needs a
    // scan is decided in `apply_rename_events`. inotify reports the rename
    // as From, To and Both, so the new name shows up in two events.
    let renamed_to: HashSet<&Path> = events
        .iter()
        .filter(|event| is_rename_both(event))
        .filter_map(|event| event.paths.get(1).map(PathBuf::as_path))
        .collect();
    for event in events.iter().filter(|event| !is_unmount(event)) {
        for path in &event.paths {
            let Some(path_str) = path.to_str() else {
                continue;
            };
            let action = classify_path_event(event.kind, path);
            // A path on a filesystem that was just unmounted is out of
            // reach, not deleted: its tracks are back when it is mounted
            // again.
            if matches!(action, PathAction::Remove | PathAction::RemoveDir)
                && unmounted.iter().any(|dir| path.starts_with(dir))
            {
                continue;
            }
            match action {
                PathAction::Import => {
                    if seen.insert(path_str) {
                        actions.import_paths.push(path_str.to_string());
                    }
                }
                PathAction::ImportDir => {
                    if !renamed_to.contains(path.as_path()) && seen.insert(path_str) {
                        actions.import_dirs.push(path_str.to_string());
                    }
                }
                PathAction::Remove => actions.remove_paths.push(path_str.to_string()),
                PathAction::RemoveDir => {
                    if seen.insert(path_str) {
                        actions.remove_dirs.push(path_str.to_string());
                    }
                }
                PathAction::Unreadable => unreadable.push(path_str),
                PathAction::Ignore => {}
            }
        }
    }
    // One line per batch: `chmod -R` on a large folder reports every file.
    if let Some(first) = unreadable.first() {
        log::warn!(
            "watcher: {} path(s) could not be examined and were left as they are (first: {first})",
            unreadable.len()
        );
    }
    actions
}

/// notify's inotify backend reports an unmounted filesystem as a removal of
/// every watched directory on it, told apart only by this note.
fn is_unmount(event: &notify::Event) -> bool {
    event.info() == Some("unmount")
}

fn is_rename_both(event: &notify::Event) -> bool {
    event.kind == EventKind::Modify(ModifyKind::Name(RenameMode::Both))
}

/// Audio files under `dirs` that are not in `already` yet. A directory
/// inside another one of `dirs` is covered by that one's scan and skipped.
fn scan_new_dirs(dirs: &[String], already: &[String]) -> Vec<String> {
    let seen: HashSet<&str> = already.iter().map(String::as_str).collect();
    let mut found: Vec<String> = Vec::new();
    for dir in dirs {
        let nested = dirs
            .iter()
            .any(|other| other != dir && Path::new(dir).starts_with(other));
        if nested {
            continue;
        }
        match folder_scanner::scan_folder(dir) {
            Ok(files) => found.extend(files),
            Err(e) => log::warn!("watcher: failed to scan {dir}: {e}"),
        }
    }
    found.retain(|file| !seen.contains(file.as_str()));
    found.sort_unstable();
    found.dedup();
    found
}

/// Process one debounced batch of filesystem events. Returns whether the
/// library changed and the ids of removed tracks — the two event triggers.
///
/// The DB lock is held only for pure DB work (renames, removals, the
/// per-chunk inserts inside `import_audio_files`). The expensive per-file
/// I/O — metadata parsing and cover extraction — runs without the lock, so
/// other DB commands stay responsive while a large batch (e.g. an album
/// dropped into a watched folder) lands.
pub fn process_event_batch(
    events: &[notify::Event],
    db: &Arc<Mutex<Connection>>,
    app_data_dir: &Path,
) -> (bool, Vec<i64>) {
    let events = pair_split_renames(events);
    let mut actions = collect_batch_actions(&events);

    // Renames and removals are pure DB work — one short lock for both.
    // Renames first: once the row is repointed, the stray From/To events
    // from the same rename are harmless — Remove misses the old path and
    // Import upserts the new one via ON CONFLICT.
    let mut removed = Removed::default();
    let mut changed = {
        let conn = db.lock_recover();
        let renamed = apply_rename_events(&conn, &events, &mut removed);
        actions.import_dirs.extend(renamed.dirs_to_scan);
        for path_str in &actions.remove_paths {
            remove_track(&conn, path_str, &mut removed);
        }
        for dir in &actions.remove_dirs {
            remove_tracks_under(&conn, dir, &mut removed);
        }
        renamed.changed || !actions.remove_paths.is_empty() || !removed.track_ids.is_empty()
    };

    // Cached covers of removed rows are deleted with the lock released.
    for cover_path in &removed.cover_paths {
        reader::remove_cover_art_file(cover_path);
    }

    // Heavy file I/O runs without the DB lock; import_audio_files locks
    // briefly per chunk to insert and logs failed files itself.
    let mut import_paths = actions.import_paths;
    let scanned = scan_new_dirs(&actions.import_dirs, &import_paths);
    import_paths.extend(scanned);
    if !import_paths.is_empty() {
        let result = import_audio_files(db, app_data_dir, &import_paths);
        changed |= !result.tracks.is_empty();
    }

    (changed, removed.track_ids)
}

/// Rows deleted while a batch is processed: their ids, and their cached
/// cover paths for the caller to delete once the DB lock is released.
#[derive(Default)]
struct Removed {
    track_ids: Vec<i64>,
    cover_paths: Vec<String>,
}

/// Delete the row for `path_str` (DB only).
fn remove_track(conn: &Connection, path_str: &str, removed: &mut Removed) {
    if let Ok(Some(track_id)) = library_repo::get_track_id_by_path(conn, path_str) {
        if let Ok(Some(cover_path)) = library_repo::delete_track_by_path(conn, path_str) {
            removed.cover_paths.push(cover_path);
        }
        removed.track_ids.push(track_id);
    }
}

/// Delete the rows of every track under the directory `dir` (DB only).
fn remove_tracks_under(conn: &Connection, dir: &str, removed: &mut Removed) {
    match library_repo::delete_tracks_by_prefix(conn, dir) {
        Ok(rows) => {
            for (track_id, cover_path) in rows {
                removed.track_ids.push(track_id);
                removed.cover_paths.extend(cover_path);
            }
        }
        Err(e) => log::warn!("watcher: failed to remove the tracks under {dir}: {e}"),
    }
}

/// Collapse split rename halves into synthetic Both events.
///
/// notify's inotify backend pairs `MOVED_FROM`/`MOVED_TO` by cookie itself
/// and stamps every rename event with a tracker, so a From/To that still
/// carries one is a genuinely lone half (moved out of / into the watched
/// tree) and is left untouched. The Windows backend has no tracker: it
/// reports the old name as `From` immediately followed by the new name as
/// `To`, so a tracker-less From directly followed by a tracker-less To is
/// paired into `Both [old, new]` for `apply_rename_events`. Anything else is
/// passed through in order. `FSEvents` (macOS) reports both sides as
/// `RenameMode::Any` with no ordering guarantee and is not paired here —
/// renames there fall back to remove + re-import.
fn pair_split_renames(events: &[notify::Event]) -> Vec<notify::Event> {
    let mut out: Vec<notify::Event> = Vec::with_capacity(events.len());
    let mut pending_from: Option<&notify::Event> = None;

    for event in events {
        if let Some(from) = pending_from.take() {
            if is_split_half(event, RenameMode::To) {
                out.push(
                    notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                        .add_path(from.paths[0].clone())
                        .add_path(event.paths[0].clone()),
                );
                continue;
            }
            out.push(from.clone());
        }
        if is_split_half(event, RenameMode::From) {
            pending_from = Some(event);
        } else {
            out.push(event.clone());
        }
    }
    if let Some(from) = pending_from {
        out.push(from.clone());
    }

    out
}

fn is_split_half(event: &notify::Event, mode: RenameMode) -> bool {
    event.kind == EventKind::Modify(ModifyKind::Name(mode))
        && event.tracker().is_none()
        && event.paths.len() == 1
}

/// Handle rename events before per-path processing. Same-filesystem
/// renames arrive as a single Both event carrying `[old, new]` — paired by
/// cookie in notify's inotify backend, or by `pair_split_renames` for the
/// Windows backend's split From/To — so repoint the DB row(s) instead of
/// delete + re-import and `play_count` plus playlist membership survive. A
/// directory rename arrives as one Both event for the dir path only (no
/// per-child events on either backend), so children are repointed by
/// prefix.
fn apply_rename_events(
    conn: &Connection,
    events: &[notify::Event],
    removed: &mut Removed,
) -> RenameOutcome {
    let mut outcome = RenameOutcome::default();

    for event in events.iter().filter(|event| is_rename_both(event)) {
        let [from, to] = event.paths.as_slice() else {
            continue;
        };
        let (Some(from_str), Some(to_str)) = (from.to_str(), to.to_str()) else {
            continue;
        };

        // Moved to a trash inside the tree: a deletion, not a rename. The
        // old path is gone, so the removal pass drops the rows.
        if folder_scanner::is_in_trash(to) {
            continue;
        }

        if to.is_dir() {
            match library_repo::update_track_paths_by_prefix(conn, from_str, to_str) {
                Ok(n) if n > 0 => outcome.changed = true,
                // Nothing under the old name was in the library: the files
                // may never have been reported, so look at what is there.
                Ok(_) => outcome.dirs_to_scan.push(to_str.to_string()),
                Err(e) => {
                    log::warn!("watcher: failed to rename folder {from_str}: {e}");
                }
            }
        } else if folder_scanner::is_supported_audio_file(to_str) {
            // Untracked source falls through: the To/Import path in the
            // main loop imports the destination as a new track.
            if let Ok(Some(_)) = library_repo::get_track_id_by_path(conn, from_str) {
                // The move may have overwritten a different tracked file
                // at the destination — drop that stale row first so the
                // path UPDATE below doesn't hit the UNIQUE constraint.
                remove_track(conn, to_str, removed);
                match library_repo::update_track_path(conn, from_str, to_str) {
                    Ok(_) => outcome.changed = true,
                    Err(e) => {
                        log::warn!("watcher: failed to rename {from_str}: {e}");
                    }
                }
            }
        }
    }

    outcome
}

/// What `apply_rename_events` did.
#[derive(Default)]
struct RenameOutcome {
    changed: bool,
    /// Renamed directories none of whose files were in the library.
    dirs_to_scan: Vec<String>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use notify::event::{AccessKind, CreateKind, ModifyKind, RemoveKind, RenameMode};

    /// inotify reports a queue overflow as an ordinary event flagged
    /// "rescan", not as an error. Events were lost, so it must be reported
    /// like one instead of being collected and ignored.
    #[test]
    fn overflow_event_is_reported_as_an_error() {
        let overflow = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert!(matches!(
            to_signal(Ok(overflow)),
            WatcherSignal::Error(message) if message == MISSED_EVENTS
        ));
    }

    #[test]
    fn ordinary_events_and_errors_keep_their_kind() {
        let event = notify::Event::new(EventKind::Create(CreateKind::File));
        assert!(matches!(to_signal(Ok(event)), WatcherSignal::Event(_)));
        assert!(matches!(
            to_signal(Err(notify::Error::generic("boom"))),
            WatcherSignal::Error(message) if message.contains("boom")
        ));
    }

    /// Errors raised while the saved folders are first watched fire before
    /// the frontend listens for `watcher-error`; they are kept so it can
    /// pick the latest one up once, after it has loaded.
    #[test]
    fn pending_error_is_handed_out_once_and_keeps_the_latest() {
        let pending = PendingWatcherError::default();
        assert_eq!(pending.take(), None);
        pending.set("first".to_string());
        pending.set("second".to_string());
        assert_eq!(pending.take(), Some("second".to_string()));
        assert_eq!(pending.take(), None);
    }

    #[test]
    fn batch_is_due_after_quiet_period() {
        let first = Instant::now();
        let last = first + Duration::from_secs(1);
        assert!(!batch_is_due(
            first,
            last,
            last + Duration::from_millis(1900)
        ));
        assert!(batch_is_due(first, last, last + DEBOUNCE));
    }

    /// A steady stream of events (large copy, a download writing for
    /// minutes) keeps pushing the quiet period back; without an age cap the
    /// batch would grow without bound and the library would never update.
    #[test]
    fn batch_is_due_once_too_old_even_if_events_keep_coming() {
        let first = Instant::now();
        let now = first + MAX_BATCH_AGE;
        let last = now - Duration::from_millis(100);
        assert!(batch_is_due(first, last, now));
        assert!(!batch_is_due(first, last, now - Duration::from_millis(200)));
    }

    /// A broken watch can fail on every event; the user must hear about it
    /// once, not once per event.
    #[test]
    fn error_reports_are_rate_limited() {
        let mut limiter = ErrorReportLimiter::default();
        let t0 = Instant::now();
        assert!(limiter.should_report(t0));
        assert!(!limiter.should_report(t0 + Duration::from_secs(1)));
        assert!(!limiter.should_report(t0 + ERROR_REPORT_INTERVAL - Duration::from_secs(1)));
        assert!(limiter.should_report(t0 + ERROR_REPORT_INTERVAL));
    }

    /// Regression: an atomic save (or delete-then-recreate within the
    /// debounce window) emits Remove for a path that exists again by the
    /// time the batch is processed. Deleting the DB row here would reset
    /// play_count and playlist membership.
    #[test]
    fn remove_event_for_existing_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(
            classify_path_event(EventKind::Remove(RemoveKind::File), &path),
            PathAction::Ignore
        );
    }

    #[test]
    fn remove_event_for_missing_file_removes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        assert_eq!(
            classify_path_event(EventKind::Remove(RemoveKind::File), &path),
            PathAction::Remove
        );
    }

    #[test]
    fn create_event_for_existing_file_imports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.flac");
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(
            classify_path_event(EventKind::Create(CreateKind::File), &path),
            PathAction::Import
        );
    }

    #[test]
    fn modify_rename_event_for_missing_file_removes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.ogg");
        assert_eq!(
            classify_path_event(EventKind::Modify(ModifyKind::Name(RenameMode::From)), &path),
            PathAction::Remove
        );
    }

    #[test]
    fn modify_event_for_existing_file_imports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.wav");
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(
            classify_path_event(EventKind::Modify(ModifyKind::Any), &path),
            PathAction::Import
        );
    }

    #[test]
    fn non_audio_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        assert_eq!(
            classify_path_event(EventKind::Remove(RemoveKind::File), &path),
            PathAction::Ignore
        );
    }

    #[test]
    fn access_event_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(
            classify_path_event(EventKind::Access(AccessKind::Read), &path),
            PathAction::Ignore
        );
    }

    /// A new file typically fires Create plus several Modify events within
    /// one debounce batch — the path must appear once in the import list,
    /// or each duplicate costs a full metadata parse.
    #[test]
    fn collect_batch_actions_dedups_import_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        std::fs::write(&path, b"x").unwrap();
        let events = [
            notify::Event::new(EventKind::Create(CreateKind::File)).add_path(path.clone()),
            notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.clone()),
            notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.clone()),
        ];

        let actions = collect_batch_actions(&events);

        assert_eq!(
            actions,
            BatchActions {
                import_paths: vec![path.to_str().unwrap().to_string()],
                ..BatchActions::default()
            }
        );
    }

    /// inotify reports a rename inside the tree three times: From, To and
    /// Both. The rows of a renamed folder are repointed, so the To half must
    /// not have every file in it parsed again.
    #[test]
    fn collect_batch_actions_does_not_scan_a_folder_renamed_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Old");
        let new = dir.path().join("New");
        std::fs::create_dir(&new).unwrap();
        let half = |mode, path: &Path| {
            notify::Event::new(EventKind::Modify(ModifyKind::Name(mode)))
                .add_path(path.to_path_buf())
                .set_tracker(1)
        };
        let events = [
            half(RenameMode::From, &old),
            half(RenameMode::To, &new),
            half(RenameMode::Both, &old).add_path(new.clone()),
        ];

        let actions = collect_batch_actions(&events);

        assert_eq!(
            actions,
            BatchActions {
                remove_dirs: vec![old.to_str().unwrap().to_string()],
                ..BatchActions::default()
            }
        );
    }

    // ---- rename (RenameMode::Both) handling ----

    use crate::models::track::Track;
    use crate::storage::{db, playlist_repo};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        db::run_migrations(&conn).unwrap();
        conn
    }

    fn insert_track_at(conn: &Connection, path: &Path) -> i64 {
        let track = Track {
            id: 0,
            file_path: path.to_str().unwrap().to_string(),
            title: "T".to_string(),
            artist: "A".to_string(),
            album: "B".to_string(),
            album_artist: None,
            duration_secs: 1.0,
            cover_art: None,
            cover_art_path: None,
            file_size_bytes: 1,
            play_count: 0,
            last_played_at: None,
        };
        library_repo::insert_track(conn, &track).unwrap()
    }

    fn rename_event(from: &Path, to: &Path) -> notify::Event {
        notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(from.to_path_buf())
            .add_path(to.to_path_buf())
    }

    /// A same-filesystem move arrives as one Both event with `[old, new]` —
    /// the row must be repointed, keeping id, `play_count` and playlist
    /// membership, instead of delete + re-import.
    #[test]
    fn rename_both_event_repoints_track() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.mp3");
        let new = dir.path().join("new.mp3");
        std::fs::write(&new, b"x").unwrap(); // file already at destination when the batch runs

        let conn = test_conn();
        let id = insert_track_at(&conn, &old);
        library_repo::increment_play_count(&conn, id).unwrap();
        let pl = playlist_repo::create_playlist(&conn, "pl").unwrap();
        playlist_repo::add_to_playlist(&conn, pl, id).unwrap();

        let mut removed = Removed::default();
        let changed = apply_rename_events(&conn, &[rename_event(&old, &new)], &mut removed).changed;

        assert!(changed);
        assert!(removed.track_ids.is_empty());
        assert_eq!(
            library_repo::get_track_id_by_path(&conn, new.to_str().unwrap()).unwrap(),
            Some(id)
        );
        assert_eq!(
            library_repo::get_track_id_by_path(&conn, old.to_str().unwrap()).unwrap(),
            None
        );
        let track = library_repo::get_track_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(track.play_count, 1);
        let pl_tracks = playlist_repo::get_playlist_tracks(&conn, pl).unwrap();
        assert_eq!(pl_tracks.len(), 1);
        assert_eq!(pl_tracks[0].id, id);
    }

    /// inotify reports a directory rename as a single Both event for the dir
    /// path — no per-child events fire, so children must be repointed by
    /// prefix or their rows go stale.
    #[test]
    fn rename_both_event_directory_repoints_children() {
        let dir = tempfile::tempdir().unwrap();
        let old_dir = dir.path().join("Album A");
        let new_dir = dir.path().join("Album B");
        std::fs::create_dir(&new_dir).unwrap(); // dir already renamed on disk

        let conn = test_conn();
        let child_id = insert_track_at(&conn, &old_dir.join("01.mp3"));
        let other_id = insert_track_at(&conn, &dir.path().join("Other").join("02.mp3"));

        let mut removed = Removed::default();
        let changed =
            apply_rename_events(&conn, &[rename_event(&old_dir, &new_dir)], &mut removed).changed;

        assert!(changed);
        assert!(removed.track_ids.is_empty());
        assert_eq!(
            library_repo::get_track_id_by_path(&conn, new_dir.join("01.mp3").to_str().unwrap())
                .unwrap(),
            Some(child_id)
        );
        assert_eq!(
            library_repo::get_track_id_by_path(
                &conn,
                dir.path().join("Other").join("02.mp3").to_str().unwrap()
            )
            .unwrap(),
            Some(other_id)
        );
    }

    /// A move that overwrites a different tracked file must drop the stale
    /// destination row (reported via removed ids) so the path UPDATE does
    /// not hit the UNIQUE constraint.
    #[test]
    fn rename_both_event_removes_displaced_destination_row() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.mp3");
        let new = dir.path().join("new.mp3");
        std::fs::write(&new, b"x").unwrap();

        let conn = test_conn();
        let moved_id = insert_track_at(&conn, &old);
        library_repo::increment_play_count(&conn, moved_id).unwrap();
        let displaced_id = insert_track_at(&conn, &new);

        let mut removed = Removed::default();
        let changed = apply_rename_events(&conn, &[rename_event(&old, &new)], &mut removed).changed;

        assert!(changed);
        assert_eq!(removed.track_ids, vec![displaced_id]);
        assert_eq!(
            library_repo::get_track_id_by_path(&conn, new.to_str().unwrap()).unwrap(),
            Some(moved_id)
        );
        let track = library_repo::get_track_by_id(&conn, moved_id)
            .unwrap()
            .unwrap();
        assert_eq!(track.play_count, 1);
    }

    // ---- split rename (From + To without tracker) pairing ----

    fn split_half(mode: RenameMode, path: &Path) -> notify::Event {
        notify::Event::new(EventKind::Modify(ModifyKind::Name(mode))).add_path(path.to_path_buf())
    }

    /// Windows reports a rename as `From` (old name) immediately followed by
    /// `To` (new name), neither carrying a tracker — they must collapse into
    /// one Both event so the row is repointed instead of delete + re-import.
    #[test]
    fn split_rename_without_tracker_pairs_into_both() {
        let old = Path::new("C:\\Music\\old.mp3");
        let new = Path::new("C:\\Music\\new.mp3");
        let events = [
            split_half(RenameMode::From, old),
            split_half(RenameMode::To, new),
        ];

        let paired = pair_split_renames(&events);

        assert_eq!(paired.len(), 1);
        assert_eq!(
            paired[0].kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::Both))
        );
        assert_eq!(paired[0].paths, vec![old.to_path_buf(), new.to_path_buf()]);
    }

    /// inotify stamps every rename half with its cookie; a From/To that
    /// still carries one is a genuinely unpaired half (moved out of / into
    /// the watched tree) and must not be glued to an unrelated event.
    #[test]
    fn split_rename_with_tracker_is_left_alone() {
        let out = Path::new("/music/left.mp3");
        let in_ = Path::new("/music/arrived.mp3");
        let events = [
            split_half(RenameMode::From, out).set_tracker(7),
            split_half(RenameMode::To, in_).set_tracker(8),
        ];

        let paired = pair_split_renames(&events);

        assert_eq!(paired.len(), 2);
        assert_eq!(
            paired[0].kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::From))
        );
        assert_eq!(
            paired[1].kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::To))
        );
    }

    /// Only an immediately following To pairs — the OS reports the two
    /// halves back to back, so anything in between means the From is a
    /// lone half and is kept as-is in its original position.
    #[test]
    fn split_rename_from_not_followed_by_to_stays_unpaired() {
        let a = Path::new("C:\\Music\\a.mp3");
        let b = Path::new("C:\\Music\\b.mp3");
        let c = Path::new("C:\\Music\\c.mp3");
        let events = [
            split_half(RenameMode::From, a),
            notify::Event::new(EventKind::Create(CreateKind::File)).add_path(b.to_path_buf()),
            split_half(RenameMode::To, c),
        ];

        let paired = pair_split_renames(&events);

        assert_eq!(paired.len(), 3);
        assert_eq!(
            paired[0].kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::From))
        );
        assert_eq!(paired[1].kind, EventKind::Create(CreateKind::File));
        assert_eq!(
            paired[2].kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::To))
        );
    }

    #[test]
    fn split_rename_trailing_from_is_kept() {
        let a = Path::new("C:\\Music\\a.mp3");
        let events = [split_half(RenameMode::From, a)];

        let paired = pair_split_renames(&events);

        assert_eq!(paired.len(), 1);
        assert_eq!(paired[0].paths, vec![a.to_path_buf()]);
    }

    #[test]
    fn split_rename_consecutive_renames_pair_in_order() {
        let a1 = Path::new("C:\\Music\\a1.mp3");
        let a2 = Path::new("C:\\Music\\a2.mp3");
        let b1 = Path::new("C:\\Music\\b1.mp3");
        let b2 = Path::new("C:\\Music\\b2.mp3");
        let events = [
            split_half(RenameMode::From, a1),
            split_half(RenameMode::To, a2),
            split_half(RenameMode::From, b1),
            split_half(RenameMode::To, b2),
        ];

        let paired = pair_split_renames(&events);

        assert_eq!(paired.len(), 2);
        assert_eq!(paired[0].paths, vec![a1.to_path_buf(), a2.to_path_buf()]);
        assert_eq!(paired[1].paths, vec![b1.to_path_buf(), b2.to_path_buf()]);
    }

    /// End to end for a Windows-style batch: the paired event must repoint
    /// the row exactly like an inotify Both event does.
    #[test]
    fn split_rename_paired_batch_repoints_track() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.mp3");
        let new = dir.path().join("new.mp3");
        std::fs::write(&new, b"x").unwrap();

        let conn = test_conn();
        let id = insert_track_at(&conn, &old);
        library_repo::increment_play_count(&conn, id).unwrap();

        let events = pair_split_renames(&[
            split_half(RenameMode::From, &old),
            split_half(RenameMode::To, &new),
        ]);
        let mut removed = Removed::default();
        let changed = apply_rename_events(&conn, &events, &mut removed).changed;

        assert!(changed);
        assert!(removed.track_ids.is_empty());
        assert_eq!(
            library_repo::get_track_id_by_path(&conn, new.to_str().unwrap()).unwrap(),
            Some(id)
        );
        let track = library_repo::get_track_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(track.play_count, 1);
    }

    /// Renaming an untracked file is not ours to handle — the To/Import path
    /// in the main loop imports the destination as a new track.
    #[test]
    fn rename_both_event_untracked_source_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.mp3");
        let new = dir.path().join("new.mp3");
        std::fs::write(&new, b"x").unwrap();

        let conn = test_conn();
        let mut removed = Removed::default();
        let changed = apply_rename_events(&conn, &[rename_event(&old, &new)], &mut removed).changed;

        assert!(!changed);
        assert!(removed.track_ids.is_empty());
        assert!(library_repo::get_all_tracks(&conn).unwrap().is_empty());
    }
}
