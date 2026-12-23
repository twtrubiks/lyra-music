//! Application state: the library, the playlists, the play queue and the
//! player mirror. It belongs to the app, not to a window, so playback goes
//! on while the window is closed to the tray and a reopened window finds
//! everything as it was.
//!
//! Playback commands go to the audio player directly. Anything that touches
//! the database or the disk runs on the background executor and comes back
//! through [`AppModel::run`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext as _, Context, EventEmitter, Global};

use crate::backend::Backend;
use crate::error::AppError;
use crate::events::BackendEvent;
use crate::i18n::{self, Locale};
use crate::logic::keyboard::{DismissTarget, resolve_dismiss_target};
use crate::logic::lrc::{ParsedLyrics, parse_lyrics};
use crate::logic::playmode::{RepeatMode, Rng};
use crate::logic::queue::{PlayQueue, Removal};
use crate::logic::reorder::{Direction, move_selected};
use crate::logic::resume::{SaveThrottle, resolve_resume_target};
use crate::logic::reveal::{ActiveView, RevealInput, RevealRequest, resolve_reveal_view};
use crate::models::player_state::PlayerState;
use crate::models::playlist::Playlist;
use crate::models::track::{FailedFile, ImportResult, Track};
use crate::settings::{self, Settings};

/// The interface language, readable from any render code.
pub struct Lang(pub Locale);

impl Global for Lang {}

/// Translate `key` into the interface language.
#[must_use]
pub fn tr(cx: &App, key: &str) -> String {
    i18n::translate(cx.global::<Lang>().0, key, &[])
}

/// Translate `key` with `{name}` placeholders filled in.
#[must_use]
pub fn trp(cx: &App, key: &str, params: &[(&str, String)]) -> String {
    i18n::translate(cx.global::<Lang>().0, key, params)
}

/// Notices raised while no window is showing (before the first one opens,
/// or while the app sits in the tray), kept for the next window.
#[derive(Default)]
struct NoticeBacklog {
    window_showing: bool,
    held: Vec<(String, NoticeLevel, bool)>,
}

impl Global for NoticeBacklog {}

const NOTICE_BACKLOG_LIMIT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    /// Something the user should see. `long` keeps it up longer.
    Notice {
        message: String,
        level: NoticeLevel,
        long: bool,
    },
    /// The 250 ms player snapshot moved the position or the play state.
    Progress,
    /// Track rows changed (in the database or in memory): lists refetch.
    TracksChanged,
    /// These tracks are leaving the library: lists drop them at once.
    TracksRemoved(Arc<HashSet<i64>>),
    /// The tracks of this playlist changed.
    PlaylistTracksChanged(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnlineStatus {
    #[default]
    Idle,
    Searching,
    NotFound,
    Error,
}

#[derive(Debug, Default)]
pub struct LyricsState {
    pub track_id: Option<i64>,
    pub lyrics: Option<ParsedLyrics>,
    pub loading: bool,
    pub online: OnlineStatus,
}

const SEEK_STEP_SECS: f64 = 5.0;
const VOLUME_STEP: f32 = 0.05;
const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(400);

#[allow(clippy::struct_excessive_bools)]
pub struct AppModel {
    backend: Arc<Backend>,
    data_dir: PathBuf,
    settings: Settings,
    settings_epoch: u64,
    settings_saved_epoch: u64,

    tracks: Vec<Track>,
    playlists: Vec<Playlist>,
    active_view: ActiveView,
    is_scanning: bool,

    queue: PlayQueue,
    rng: Rng,
    current_track: Option<Track>,
    is_playing: bool,
    position_secs: f64,
    duration_secs: f64,
    volume: f32,
    queue_source_playlist: Option<i64>,
    /// The queue ran out; the saved playlist position was rewound to the
    /// first track and must not be overwritten by the ended track.
    queue_finished: bool,
    last_completion_seq: Option<u64>,
    /// Player snapshots taken before this moment describe the track that was
    /// playing before a manual change and must not move the queue.
    last_manual_change: Instant,
    save_throttle: SaveThrottle,

    mini_mode: bool,
    show_lyrics: bool,
    lyrics: LyricsState,
    reveal: Option<RevealRequest>,
}

impl EventEmitter<AppEvent> for AppModel {}

impl AppModel {
    pub fn new(
        backend: Arc<Backend>,
        data_dir: PathBuf,
        settings: Settings,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            backend,
            data_dir,
            settings,
            settings_epoch: 0,
            settings_saved_epoch: 0,
            tracks: Vec::new(),
            playlists: Vec::new(),
            active_view: ActiveView::Library,
            is_scanning: false,
            queue: PlayQueue::default(),
            rng: Rng::from_entropy(),
            current_track: None,
            is_playing: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            volume: 0.5,
            queue_source_playlist: None,
            queue_finished: false,
            last_completion_seq: None,
            last_manual_change: Instant::now(),
            save_throttle: SaveThrottle::default(),
            mini_mode: false,
            show_lyrics: false,
            lyrics: LyricsState::default(),
            reveal: None,
        };
        this.load_library("action.loadLibrary", cx);
        this.load_playlists("action.loadPlaylists", cx);
        if let Some(message) = this.backend.take_watcher_error() {
            Self::notify_watcher_error(&message, cx);
        }
        this
    }

    // ── Plumbing ────────────────────────────────────────────────────────

    /// Run `work` on the background executor, then `done` back here with its
    /// result. Nothing happens if the model is gone by then.
    pub fn run<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Backend) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let backend = Arc::clone(&self.backend);
        let task = cx.background_spawn(async move { work(&backend) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| done(this, result, cx)).ok();
        })
        .detach();
    }

    fn notice(message: String, level: NoticeLevel, long: bool, cx: &mut Context<Self>) {
        let backlog = cx.default_global::<NoticeBacklog>();
        if backlog.window_showing {
            cx.emit(AppEvent::Notice {
                message,
                level,
                long,
            });
        } else {
            if backlog.held.len() == NOTICE_BACKLOG_LIMIT {
                backlog.held.remove(0);
            }
            backlog.held.push((message, level, long));
        }
    }

    /// A window is showing now: hand over what was raised while none was.
    pub fn window_opened(cx: &mut App) -> Vec<(String, NoticeLevel, bool)> {
        let backlog = cx.default_global::<NoticeBacklog>();
        backlog.window_showing = true;
        std::mem::take(&mut backlog.held)
    }

    pub fn window_closed(cx: &mut App) {
        cx.default_global::<NoticeBacklog>().window_showing = false;
    }

    /// Write settings that are still waiting out the save delay.
    pub fn flush_settings(&mut self) {
        if self.settings_epoch != self.settings_saved_epoch {
            self.save_settings();
        }
    }

    /// Tell the user that `action` (an `action.*` message key) failed.
    pub fn notify_critical(action: &str, err: &dyn std::fmt::Display, cx: &mut Context<Self>) {
        let message = err.to_string();
        log::error!("{action}: {message}");
        let text = trp(
            cx,
            "error.failed",
            &[("context", tr(cx, action)), ("message", message)],
        );
        Self::notice(text, NoticeLevel::Error, false, cx);
    }

    pub fn notify_warning(key: &str, cx: &mut Context<Self>) {
        Self::notice(tr(cx, key), NoticeLevel::Warn, false, cx);
    }

    fn notify_import_result(result: &ImportResult, cx: &mut Context<Self>) {
        if !result.failed_files.is_empty() {
            Self::notify_failed_imports(&result.failed_files, cx);
        } else if result.tracks.is_empty() {
            Self::notify_warning("import.noFiles", cx);
        }
    }

    fn notify_failed_imports(failed: &[FailedFile], cx: &mut Context<Self>) {
        let count = failed.len();
        let shown = failed
            .iter()
            .take(3)
            .map(|f| {
                f.file_path
                    .rsplit('/')
                    .next()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&f.file_path)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let names = if count > 3 {
            let more = trp(cx, "import.andMore", &[("count", (count - 3).to_string())]);
            format!("{shown} {more}")
        } else {
            shown
        };
        let text = trp(
            cx,
            "import.failed",
            &[("count", count.to_string()), ("names", names)],
        );
        Self::notice(text, NoticeLevel::Warn, true, cx);
    }

    fn notify_watcher_error(message: &str, cx: &mut Context<Self>) {
        log::warn!("folder watcher error: {message}");
        let text = trp(cx, "error.watcher", &[("message", message.to_owned())]);
        Self::notice(text, NoticeLevel::Warn, true, cx);
    }

    // ── Read access ─────────────────────────────────────────────────────

    #[must_use]
    pub fn backend(&self) -> Arc<Backend> {
        Arc::clone(&self.backend)
    }

    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    #[must_use]
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    #[must_use]
    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    #[must_use]
    pub fn playlist(&self, id: i64) -> Option<&Playlist> {
        self.playlists.iter().find(|pl| pl.id == id)
    }

    #[must_use]
    pub fn active_view(&self) -> &ActiveView {
        &self.active_view
    }

    #[must_use]
    pub fn is_scanning(&self) -> bool {
        self.is_scanning
    }

    #[must_use]
    pub fn current_track(&self) -> Option<&Track> {
        self.current_track.as_ref()
    }

    #[must_use]
    pub fn current_track_id(&self) -> Option<i64> {
        self.current_track.as_ref().map(|t| t.id)
    }

    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    #[must_use]
    pub fn position_secs(&self) -> f64 {
        self.position_secs
    }

    #[must_use]
    pub fn duration_secs(&self) -> f64 {
        self.duration_secs
    }

    #[must_use]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    #[must_use]
    pub fn shuffle(&self) -> bool {
        self.queue.shuffle()
    }

    #[must_use]
    pub fn repeat(&self) -> RepeatMode {
        self.queue.repeat()
    }

    #[must_use]
    pub fn can_next(&self) -> bool {
        self.queue.next_index().is_some()
    }

    #[must_use]
    pub fn can_prev(&self) -> bool {
        self.queue.prev_index().is_some()
    }

    #[must_use]
    pub fn mini_mode(&self) -> bool {
        self.mini_mode
    }

    #[must_use]
    pub fn show_lyrics(&self) -> bool {
        self.show_lyrics
    }

    #[must_use]
    pub fn lyrics(&self) -> &LyricsState {
        &self.lyrics
    }

    /// The playlist on screen, which is where dropped files also go.
    #[must_use]
    pub fn drop_target_playlist(&self) -> Option<&Playlist> {
        match self.active_view {
            ActiveView::Playlist(id) => self.playlist(id),
            _ => None,
        }
    }

    // ── Settings ────────────────────────────────────────────────────────

    fn save_settings(&mut self) {
        self.settings_saved_epoch = self.settings_epoch;
        if let Err(err) = settings::save(&self.data_dir, &self.settings) {
            log::warn!("Save settings: {err}");
        }
    }

    /// Change the settings and write them shortly after; a burst of changes
    /// (dragging a column edge) is written once.
    pub fn update_settings(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Settings)) {
        edit(&mut self.settings);
        self.settings_epoch += 1;
        let epoch = self.settings_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTINGS_SAVE_DELAY).await;
            this.update(cx, |this, _| {
                if this.settings_epoch == epoch {
                    this.flush_settings();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn toggle_locale(&mut self, cx: &mut Context<Self>) {
        let next = cx.global::<Lang>().0.toggled();
        cx.set_global(Lang(next));
        self.settings.locale = Some(next);
        self.settings_epoch += 1;
        self.save_settings();
        cx.refresh_windows();
        cx.notify();
    }

    // ── Navigation ──────────────────────────────────────────────────────

    pub fn set_active_view(&mut self, view: ActiveView, cx: &mut Context<Self>) {
        if self.active_view != view {
            self.active_view = view;
            cx.notify();
        }
    }

    pub fn toggle_mini_mode(&mut self, cx: &mut Context<Self>) {
        self.mini_mode = !self.mini_mode;
        cx.notify();
    }

    pub fn toggle_lyrics(&mut self, cx: &mut Context<Self>) {
        self.show_lyrics = !self.show_lyrics;
        cx.notify();
    }

    /// Escape: close the lyrics panel, else leave mini mode.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        match resolve_dismiss_target(self.mini_mode, self.show_lyrics) {
            DismissTarget::Lyrics => self.show_lyrics = false,
            DismissTarget::Mini => self.mini_mode = false,
        }
        cx.notify();
    }

    /// Show the playing track in a track list, switching view when needed.
    /// `listed_in_view` says whether the list on screen has it right now.
    pub fn reveal_playing(&mut self, listed_in_view: bool, cx: &mut Context<Self>) {
        let Some(track_id) = self.current_track_id() else {
            return;
        };
        if self.mini_mode {
            return;
        }
        let playlists: Vec<(i64, &[i64])> = self
            .playlists
            .iter()
            .map(|pl| (pl.id, pl.track_ids.as_slice()))
            .collect();
        let target = resolve_reveal_view(&RevealInput {
            active_view: &self.active_view,
            track_id,
            listed_in_view,
            in_library: self.tracks.iter().any(|t| t.id == track_id),
            source_playlist_id: self.queue_source_playlist,
            playlists: &playlists,
        });
        let Some(target) = target else {
            return;
        };
        self.active_view = target;
        self.show_lyrics = false;
        self.reveal = Some(RevealRequest {
            track_id,
            at: Instant::now(),
        });
        cx.notify();
    }

    /// The pending reveal request, if it has not gone stale.
    #[must_use]
    pub fn reveal_request(&self) -> Option<RevealRequest> {
        self.reveal.filter(|r| r.is_fresh(Instant::now()))
    }

    pub fn clear_reveal(&mut self) {
        self.reveal = None;
    }

    // ── Library ─────────────────────────────────────────────────────────

    fn set_tracks(&mut self, fresh: Vec<Track>, cx: &mut Context<Self>) {
        self.queue.refresh_from(&fresh);
        if let Some(current) = &mut self.current_track
            && let Some(updated) = fresh.iter().find(|t| t.id == current.id)
        {
            *current = updated.clone();
        }
        self.tracks = fresh;
        cx.emit(AppEvent::TracksChanged);
        cx.notify();
    }

    fn load_library(&mut self, action: &'static str, cx: &mut Context<Self>) {
        self.run(
            cx,
            Backend::get_all_tracks,
            move |this, result, cx| match result {
                Ok(tracks) => this.set_tracks(tracks, cx),
                Err(err) => Self::notify_critical(action, &err, cx),
            },
        );
    }

    /// One track's metadata was rewritten.
    pub fn apply_updated_track(&mut self, updated: Track, cx: &mut Context<Self>) {
        self.queue.refresh_from(std::slice::from_ref(&updated));
        if self.current_track_id() == Some(updated.id) {
            self.current_track = Some(updated.clone());
        }
        if let Some(slot) = self.tracks.iter_mut().find(|t| t.id == updated.id) {
            *slot = updated;
        }
        cx.emit(AppEvent::TracksChanged);
        cx.notify();
    }

    fn finish_import(
        &mut self,
        result: Result<ImportResult, AppError>,
        fresh: Result<Vec<Track>, AppError>,
        action: &'static str,
        target_playlist: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.is_scanning = false;
        cx.notify();
        let result = match (result, fresh) {
            (Ok(result), Ok(fresh)) => {
                self.set_tracks(fresh, cx);
                result
            }
            (Err(err), _) | (_, Err(err)) => {
                Self::notify_critical(action, &err, cx);
                return;
            }
        };
        Self::notify_import_result(&result, cx);
        if let Some(playlist_id) = target_playlist {
            let mut seen = HashSet::new();
            let ids: Vec<i64> = result
                .tracks
                .iter()
                .map(|t| t.id)
                .filter(|id| seen.insert(*id))
                .collect();
            self.add_to_playlist(playlist_id, ids, true, cx);
        }
    }

    /// Import dropped files and folders. With a playlist on screen the
    /// imported tracks also go into that playlist.
    pub fn import_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if self.is_scanning || paths.is_empty() {
            return;
        }
        let target = self.drop_target_playlist().map(|pl| pl.id);
        self.is_scanning = true;
        cx.notify();
        self.run(
            cx,
            move |backend| (backend.import_paths(&paths), backend.get_all_tracks()),
            move |this, (result, fresh), cx| {
                this.finish_import(Ok(result), fresh, "action.importDropped", target, cx);
            },
        );
    }

    /// Scan a folder into the library and start watching it.
    pub fn scan_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.is_scanning {
            return;
        }
        self.is_scanning = true;
        cx.notify();
        self.run(
            cx,
            move |backend| (backend.scan_folder(&folder), backend.get_all_tracks()),
            |this, (result, fresh), cx| {
                this.finish_import(result, fresh, "action.scanFolder", None, cx);
            },
        );
    }

    /// Drop tracks from the library, or move their files to the trash, at
    /// once on screen; the ones the backend could not process come back.
    pub fn delete_tracks(&mut self, tracks: Vec<Track>, trash: bool, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        let action = if trash {
            "action.trashTracks"
        } else {
            "action.removeTracks"
        };
        let ids: HashSet<i64> = tracks.iter().map(|t| t.id).collect();
        self.tracks.retain(|t| !ids.contains(&t.id));
        self.handle_tracks_removed(&ids, cx);
        cx.emit(AppEvent::TracksRemoved(Arc::new(ids)));
        cx.notify();

        let id_list: Vec<i64> = tracks.iter().map(|t| t.id).collect();
        self.run(
            cx,
            move |backend| {
                if trash {
                    backend.trash_tracks(&id_list)
                } else {
                    backend.remove_tracks(&id_list)
                }
            },
            move |this, result, cx| {
                match result {
                    Ok(result) => {
                        if let Some(first) = result.failed.first() {
                            let done: HashSet<i64> = result.succeeded_ids.iter().copied().collect();
                            this.tracks
                                .extend(tracks.into_iter().filter(|t| !done.contains(&t.id)));
                            Self::notify_critical(action, &first.error, cx);
                        }
                    }
                    Err(err) => {
                        this.tracks.extend(tracks);
                        Self::notify_critical(action, &err, cx);
                    }
                }
                cx.emit(AppEvent::TracksChanged);
                cx.notify();
            },
        );
    }

    /// Tracks left the library: fix the playlists and the queue, and move
    /// playback on when the playing track is among them.
    fn handle_tracks_removed(&mut self, ids: &HashSet<i64>, cx: &mut Context<Self>) {
        for playlist in &mut self.playlists {
            playlist.track_ids.retain(|id| !ids.contains(id));
        }
        match self.queue.remove_tracks(ids) {
            Removal::NotQueued => {}
            Removal::Upcoming => self.requeue_next(),
            Removal::Current { next } => {
                self.backend.stop();
                if let Some(index) = next {
                    self.last_manual_change = Instant::now();
                    self.play_track_at(index, cx);
                } else {
                    self.queue.clear_current();
                    self.is_playing = false;
                    self.position_secs = 0.0;
                    self.duration_secs = 0.0;
                    self.set_current_track(None, cx);
                }
            }
        }
        cx.notify();
    }

    // ── Playlists ───────────────────────────────────────────────────────

    fn load_playlists(&mut self, action: &'static str, cx: &mut Context<Self>) {
        self.run(
            cx,
            Backend::get_all_playlists,
            move |this, result, cx| match result {
                Ok(playlists) => {
                    this.playlists = playlists;
                    cx.notify();
                }
                Err(err) => Self::notify_critical(action, &err, cx),
            },
        );
    }

    /// Run a playlist change, then reload the playlists whatever happened.
    fn change_playlists(
        &mut self,
        action: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Backend) -> Result<(), AppError> + Send + 'static,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.run(
            cx,
            move |backend| (work(backend), backend.get_all_playlists()),
            move |this, (result, playlists), cx| {
                if let Ok(playlists) = playlists {
                    this.playlists = playlists;
                }
                match result {
                    Ok(()) => done(this, cx),
                    Err(err) => Self::notify_critical(action, &err, cx),
                }
                cx.notify();
            },
        );
    }

    pub fn create_playlist(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.change_playlists(
            "action.createPlaylist",
            cx,
            move |backend| backend.create_playlist(&name).map(|_| ()),
            |_, _| {},
        );
    }

    pub fn rename_playlist(&mut self, id: i64, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.change_playlists(
            "action.renamePlaylist",
            cx,
            move |backend| backend.rename_playlist(id, &name),
            |_, _| {},
        );
    }

    pub fn delete_playlist(&mut self, id: i64, cx: &mut Context<Self>) {
        self.change_playlists(
            "action.deletePlaylist",
            cx,
            move |backend| backend.delete_playlist(id),
            move |this, _| {
                if this.active_view == ActiveView::Playlist(id) {
                    this.active_view = ActiveView::Library;
                }
            },
        );
    }

    #[must_use]
    pub fn can_move_playlist(&self, id: i64, direction: Direction) -> bool {
        let edge = match direction {
            Direction::Up => self.playlists.first(),
            Direction::Down => self.playlists.last(),
        };
        self.playlists.len() > 1 && edge.is_some_and(|pl| pl.id != id)
    }

    pub fn move_playlist(&mut self, id: i64, direction: Direction, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.playlists.iter().map(|pl| pl.id).collect();
        let Some(order) = move_selected(&ids, &HashSet::from([id]), direction) else {
            return;
        };
        self.playlists
            .sort_by_key(|pl| order.iter().position(|id| *id == pl.id));
        cx.notify();
        self.run(
            cx,
            move |backend| {
                let result = backend.reorder_playlists(&order);
                // On failure show what the database really has.
                let actual = result.is_err().then(|| backend.get_all_playlists());
                (result, actual)
            },
            |this, (result, actual), cx| {
                if let Err(err) = result {
                    log::warn!("Reorder playlists: {err}");
                    if let Some(Ok(playlists)) = actual {
                        this.playlists = playlists;
                        cx.notify();
                    }
                }
            },
        );
    }

    /// Add tracks to a playlist. `critical` shows a failure to the user;
    /// otherwise it is only logged.
    pub fn add_to_playlist(
        &mut self,
        playlist_id: i64,
        ids: Vec<i64>,
        critical: bool,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let sent = ids.clone();
        self.run(
            cx,
            move |backend| backend.batch_add_to_playlist(playlist_id, &sent),
            move |this, result, cx| match result {
                Ok(()) => {
                    if let Some(playlist) =
                        this.playlists.iter_mut().find(|pl| pl.id == playlist_id)
                    {
                        let existing: HashSet<i64> = playlist.track_ids.iter().copied().collect();
                        playlist
                            .track_ids
                            .extend(ids.into_iter().filter(|id| !existing.contains(id)));
                    }
                    cx.emit(AppEvent::PlaylistTracksChanged(playlist_id));
                    cx.notify();
                }
                Err(err) if critical => Self::notify_critical("action.addToPlaylist", &err, cx),
                Err(err) => log::warn!("Add to playlist: {err}"),
            },
        );
    }

    pub fn remove_from_playlist(
        &mut self,
        playlist_id: i64,
        ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let removed: HashSet<i64> = ids.iter().copied().collect();
        let snapshot = self.playlist(playlist_id).map(|pl| pl.track_ids.clone());
        if let Some(playlist) = self.playlists.iter_mut().find(|pl| pl.id == playlist_id) {
            playlist.track_ids.retain(|id| !removed.contains(id));
        }
        self.run(
            cx,
            move |backend| backend.batch_remove_from_playlist(playlist_id, &ids),
            move |this, result, cx| {
                match result {
                    Ok(()) => {
                        if this.queue_source_playlist == Some(playlist_id)
                            && this.queue.remove_upcoming(&removed)
                        {
                            this.requeue_next();
                        }
                    }
                    Err(err) => {
                        if let (Some(track_ids), Some(playlist)) = (
                            snapshot,
                            this.playlists.iter_mut().find(|pl| pl.id == playlist_id),
                        ) {
                            playlist.track_ids = track_ids;
                        }
                        Self::notify_critical("action.removeFromPlaylist", &err, cx);
                    }
                }
                cx.emit(AppEvent::PlaylistTracksChanged(playlist_id));
                cx.notify();
            },
        );
    }

    /// Store a new track order for a playlist; the caller already shows it.
    pub fn reorder_playlist(&mut self, playlist_id: i64, ids: Vec<i64>, cx: &mut Context<Self>) {
        if let Some(playlist) = self.playlists.iter_mut().find(|pl| pl.id == playlist_id) {
            playlist.track_ids.clone_from(&ids);
        }
        let sent = ids.clone();
        self.run(
            cx,
            move |backend| backend.reorder_playlist(playlist_id, &sent),
            move |this, result, cx| match result {
                Ok(()) => {
                    if this.queue_source_playlist == Some(playlist_id) && this.queue.reorder(&ids) {
                        this.requeue_next();
                        cx.notify();
                    }
                }
                Err(err) => {
                    Self::notify_critical("action.reorderPlaylist", &err, cx);
                    cx.emit(AppEvent::PlaylistTracksChanged(playlist_id));
                }
            },
        );
    }

    // ── Playback ────────────────────────────────────────────────────────

    fn set_current_track(&mut self, track: Option<Track>, cx: &mut Context<Self>) {
        let changed = self.current_track_id() != track.as_ref().map(|t| t.id);
        self.current_track = track;
        if changed {
            self.load_lyrics(cx);
        }
    }

    fn play_track_at(&mut self, index: usize, cx: &mut Context<Self>) {
        self.queue_finished = false;
        let Some(track) = self.queue.track_at(index).cloned() else {
            return;
        };
        self.queue.set_current(Some(index));
        self.position_secs = 0.0;
        self.duration_secs = track.duration_secs;
        let started = self
            .backend
            .play_track(&track.file_path, track.id, track.duration_secs);
        // Any snapshot taken before the player switched is now stale.
        self.last_manual_change = Instant::now();
        self.set_current_track(Some(track), cx);
        match started {
            Ok(()) => {
                self.is_playing = true;
                self.queue_next();
            }
            Err(err) => Self::notify_critical("action.playTrack", &err, cx),
        }
        cx.emit(AppEvent::Progress);
        cx.notify();
    }

    /// Tell the audio player what follows the current track, for gapless
    /// playback.
    fn queue_next(&self) {
        match self.queue.next_index().and_then(|i| self.queue.track_at(i)) {
            Some(next) => {
                if let Err(err) =
                    self.backend
                        .queue_next_track(&next.file_path, next.id, next.duration_secs)
                {
                    log::warn!("Queue next track: {err}");
                }
            }
            None => self.backend.clear_queued_next_track(),
        }
    }

    fn requeue_next(&self) {
        if self.current_track.is_some() && self.queue.current_index().is_some() {
            self.queue_next();
        }
    }

    /// Play `track_id` from `list`, which becomes the queue.
    pub fn start_playing(
        &mut self,
        track_id: i64,
        list: Vec<Track>,
        source_playlist: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = list.iter().position(|t| t.id == track_id) else {
            return;
        };
        self.last_manual_change = Instant::now();
        self.queue.replace(list, Some(index), &mut self.rng);
        self.queue_source_playlist = source_playlist;
        self.save_throttle.reset();
        self.play_track_at(index, cx);
    }

    /// Play a playlist from where it was left: the saved track at the saved
    /// position, or from the top when nothing usable was saved.
    pub fn resume_playlist(
        &mut self,
        playlist_id: i64,
        tracks: Vec<Track>,
        cx: &mut Context<Self>,
    ) {
        if tracks.is_empty() {
            return;
        }
        self.run(
            cx,
            move |backend| backend.get_last_playback_position(playlist_id),
            move |this, saved, cx| {
                let target = match saved {
                    Ok((track_id, secs)) => resolve_resume_target(&tracks, track_id, secs),
                    Err(err) => {
                        log::warn!("Get last playback position: {err}");
                        None
                    }
                };
                let (index, secs) = target.unwrap_or((0, 0.0));
                let track_id = tracks[index].id;
                this.start_playing(track_id, tracks, Some(playlist_id), cx);
                if secs > 0.0 && this.current_track_id() == Some(track_id) {
                    this.seek(secs, cx);
                }
            },
        );
    }

    pub fn toggle_play_pause(&mut self, cx: &mut Context<Self>) {
        if self.current_track.is_none() {
            return;
        }
        if self.is_playing {
            self.backend.pause();
        } else if !self.backend.resume() {
            self.replay_current(cx);
            return;
        }
        self.is_playing = !self.is_playing;
        cx.emit(AppEvent::Progress);
        cx.notify();
    }

    /// Start the current track again from the top. For when the player has
    /// nothing loaded to resume: the queue ran out, or the load failed.
    fn replay_current(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.queue.current_index() {
            self.last_manual_change = Instant::now();
            self.play_track_at(index, cx);
        }
    }

    pub fn seek(&mut self, secs: f64, cx: &mut Context<Self>) {
        if self.current_track.is_none() {
            return;
        }
        self.position_secs = secs;
        if let Err(err) = self.backend.seek(secs) {
            log::warn!("Seek: {err}");
        }
        // Seeking drops what the player had lined up.
        self.queue_next();
        cx.emit(AppEvent::Progress);
    }

    pub fn seek_by(&mut self, forward: bool, cx: &mut Context<Self>) {
        let target = if forward {
            (self.position_secs + SEEK_STEP_SECS).min(self.duration_secs)
        } else {
            (self.position_secs - SEEK_STEP_SECS).max(0.0)
        };
        self.seek(target, cx);
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = volume.clamp(0.0, 1.0);
        self.volume = volume;
        if let Err(err) = self.backend.set_volume(volume) {
            log::warn!("Set volume: {err}");
        }
        cx.emit(AppEvent::Progress);
    }

    pub fn change_volume(&mut self, up: bool, cx: &mut Context<Self>) {
        let step = if up { VOLUME_STEP } else { -VOLUME_STEP };
        self.set_volume(self.volume + step, cx);
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.queue.next_index() {
            self.last_manual_change = Instant::now();
            self.play_track_at(index, cx);
        }
    }

    pub fn prev(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.queue.prev_index() {
            self.last_manual_change = Instant::now();
            self.play_track_at(index, cx);
        }
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.queue.toggle_shuffle(&mut self.rng);
        self.requeue_next();
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.queue.cycle_repeat();
        self.requeue_next();
        cx.notify();
    }

    // ── Events from the backend ─────────────────────────────────────────

    /// Handle an event from a backend thread. `at` is when it was produced.
    /// Window and quit events are not for the model and are ignored here.
    pub fn handle_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::PlayerState(state, at) => self.apply_player_state(&state, at, cx),
            BackendEvent::LibraryChanged => {
                self.run(
                    cx,
                    Backend::get_all_tracks,
                    |this, result, cx| match result {
                        Ok(tracks) => this.set_tracks(tracks, cx),
                        Err(err) => log::warn!("Auto-refresh library: {err}"),
                    },
                );
            }
            BackendEvent::TracksRemoved(ids) => {
                let ids: HashSet<i64> = ids.into_iter().collect();
                self.tracks.retain(|t| !ids.contains(&t.id));
                self.handle_tracks_removed(&ids, cx);
                cx.emit(AppEvent::TracksRemoved(Arc::new(ids)));
            }
            BackendEvent::WatcherError(message) => Self::notify_watcher_error(&message, cx),
            BackendEvent::Next => self.next(cx),
            BackendEvent::Previous => self.prev(cx),
            BackendEvent::Play => {
                if !self.backend.resume() {
                    self.replay_current(cx);
                }
            }
            BackendEvent::ShowWindow | BackendEvent::ToggleWindow | BackendEvent::Quit => {}
        }
    }

    fn apply_player_state(&mut self, state: &PlayerState, at: Instant, cx: &mut Context<Self>) {
        let was_playing = self.is_playing;
        let before = (self.position_secs, self.duration_secs, self.volume);
        self.is_playing = state.is_playing;
        self.position_secs = state.position_secs;
        if state.duration_secs > 0.0 {
            self.duration_secs = state.duration_secs;
        }
        self.volume = state.volume;
        // Four snapshots arrive every second, playing or not. One that says
        // nothing new must not redraw the window.
        #[allow(clippy::float_cmp)]
        let moved = was_playing != self.is_playing
            || before != (self.position_secs, self.duration_secs, self.volume);

        // A completed play was counted in the database; mirror it here. The
        // first snapshot only sets the baseline.
        match self.last_completion_seq {
            None => self.last_completion_seq = Some(state.completion_seq),
            Some(seen) if state.completion_seq > seen => {
                self.last_completion_seq = Some(state.completion_seq);
                if let Some(track_id) = state.last_completed_track_id {
                    self.add_local_play(track_id, cx);
                }
            }
            Some(_) => {}
        }

        let current_id = self.current_track_id();
        if let (Some(playlist_id), Some(track_id)) = (self.queue_source_playlist, current_id)
            && state.current_track_id == Some(track_id)
            && !state.track_ended
            && !state.gapless_transitioned
            && !self.queue_finished
        {
            self.maybe_save_position(
                playlist_id,
                track_id,
                state.position_secs,
                state.is_playing,
                cx,
            );
        }

        // A snapshot from before a manual track change still describes the
        // previous track; letting it through would pull the queue back.
        let fresh = at >= self.last_manual_change;
        if fresh {
            match state.current_track_id {
                Some(new_id) if state.gapless_transitioned => self.follow_gapless(new_id, cx),
                id if state.track_ended && id == current_id => self.auto_advance(cx),
                Some(new_id)
                    if state.is_playing
                        && current_id.is_some_and(|id| id != new_id)
                        && self.queue.contains(new_id) =>
                {
                    self.follow_gapless(new_id, cx);
                }
                _ => {}
            }
        }

        if moved {
            cx.emit(AppEvent::Progress);
        }
        if was_playing != self.is_playing {
            cx.notify();
        }
    }

    fn add_local_play(&mut self, track_id: i64, cx: &mut Context<Self>) {
        self.queue.add_play(track_id);
        if let Some(track) = self.tracks.iter_mut().find(|t| t.id == track_id) {
            track.play_count += 1;
        }
        if let Some(current) = &mut self.current_track
            && current.id == track_id
        {
            current.play_count += 1;
        }
        cx.emit(AppEvent::TracksChanged);
    }

    fn maybe_save_position(
        &mut self,
        playlist_id: i64,
        track_id: i64,
        secs: f64,
        is_playing: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .save_throttle
            .should_save(track_id, secs, is_playing, Instant::now())
        {
            return;
        }
        self.run(
            cx,
            move |backend| backend.save_playback_position(playlist_id, track_id, secs),
            |_, result, _| {
                if let Err(err) = result {
                    log::warn!("Save playback position: {err}");
                }
            },
        );
    }

    /// The audio player moved on to the track it had lined up.
    fn follow_gapless(&mut self, new_id: i64, cx: &mut Context<Self>) {
        let expected = self
            .queue
            .next_index()
            .filter(|&i| self.queue.track_at(i).is_some_and(|t| t.id == new_id));
        let Some(index) = expected.or_else(|| self.queue.index_of(new_id)) else {
            return;
        };
        let Some(track) = self.queue.track_at(index).cloned() else {
            return;
        };
        self.queue.set_current(Some(index));
        self.position_secs = 0.0;
        self.duration_secs = track.duration_secs;
        self.set_current_track(Some(track), cx);
        self.queue_next();
        cx.notify();
    }

    /// The track ended with nothing lined up in the audio player.
    fn auto_advance(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.queue.next_index() {
            self.play_track_at(index, cx);
            return;
        }
        self.is_playing = false;
        // The queue ran out: next time the playlist starts from the top
        // rather than at the end of its last track.
        if let (Some(playlist_id), Some(first)) = (
            self.queue_source_playlist,
            self.queue.track_at(0).map(|t| t.id),
        ) && !self.queue_finished
        {
            self.maybe_save_position(playlist_id, first, 0.0, false, cx);
            self.queue_finished = true;
        }
        cx.notify();
    }

    // ── Lyrics ──────────────────────────────────────────────────────────

    fn load_lyrics(&mut self, cx: &mut Context<Self>) {
        let track_id = self.current_track_id();
        self.lyrics = LyricsState {
            track_id,
            lyrics: None,
            loading: track_id.is_some(),
            online: OnlineStatus::Idle,
        };
        cx.notify();
        let Some(id) = track_id else {
            return;
        };
        self.run(
            cx,
            move |backend| backend.get_track_lyrics(id),
            move |this, result, cx| {
                if this.lyrics.track_id != Some(id) {
                    return;
                }
                this.lyrics.loading = false;
                match result {
                    Ok(raw) => this.lyrics.lyrics = raw.as_deref().and_then(parse_lyrics),
                    Err(err) => log::warn!("Load lyrics: {err}"),
                }
                cx.notify();
            },
        );
    }

    /// Look the current track's lyrics up online. Plain lyrics are only
    /// replaced by synced ones.
    pub fn search_lyrics_online(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.lyrics.track_id else {
            return;
        };
        if self.lyrics.online == OnlineStatus::Searching {
            return;
        }
        self.lyrics.online = OnlineStatus::Searching;
        cx.notify();
        self.run(
            cx,
            move |backend| backend.fetch_lyrics_online(id),
            move |this, result, cx| {
                if this.lyrics.track_id != Some(id) {
                    return;
                }
                match result {
                    Ok(raw) => {
                        let parsed = raw.as_deref().and_then(parse_lyrics);
                        let upgrade = match (&parsed, &this.lyrics.lyrics) {
                            (None, _) => false,
                            (Some(found), Some(_)) => found.is_synced(),
                            (Some(_), None) => true,
                        };
                        if upgrade {
                            this.lyrics.lyrics = parsed;
                            this.lyrics.online = OnlineStatus::Idle;
                        } else {
                            this.lyrics.online = OnlineStatus::NotFound;
                        }
                    }
                    Err(err) => {
                        this.lyrics.online = OnlineStatus::Error;
                        log::warn!("Fetch lyrics online: {err}");
                    }
                }
                cx.notify();
            },
        );
    }
}
