//! What the background threads (player polling, folder watcher, tray, MPRIS)
//! tell the UI. They never touch UI state themselves: they hand an event to
//! the sink, and the UI applies it on its own thread.

use std::sync::Arc;
use std::time::Instant;

use crate::models::player_state::PlayerState;

#[derive(Debug, Clone)]
pub enum BackendEvent {
    /// The 250 ms snapshot of the player, and when it was taken.
    PlayerState(PlayerState, Instant),
    /// The watcher landed changes in the DB: refetch.
    LibraryChanged,
    /// Files deleted from disk; their rows are already gone.
    TracksRemoved(Vec<i64>),
    WatcherError(String),
    /// Tray / media keys. The play queue lives in the UI, so these are
    /// forwarded instead of handled where they arrive.
    Next,
    Previous,
    /// Play was asked for with no track loaded in the player (the queue ran
    /// out, or the load failed): only the queue knows what to start.
    Play,
    ShowWindow,
    /// Left click on the tray icon.
    ToggleWindow,
    Quit,
}

pub type EventSink = Arc<dyn Fn(BackendEvent) + Send + Sync>;
