//! System tray (Linux `StatusNotifierItem`, via ksni). GPUI has no tray API.
//!
//! The menu runs on ksni's own thread. Play / pause goes straight to the
//! player; everything else is forwarded to the UI, which owns the play queue
//! and the window. Menu labels are not translated.

use ksni::blocking::TrayMethods;

use crate::audio::SharedPlayer;
use crate::events::{BackendEvent, EventSink};
use crate::lock::LockRecover;

/// 32×32, ARGB32 in network byte order: the format the tray protocol wants,
/// converted once from the app icon so no image decoder is needed at run time.
const ICON_ARGB: &[u8] = include_bytes!("../assets/tray-32.argb");
const ICON_SIZE: i32 = 32;

struct LyraTray {
    sink: EventSink,
    player: SharedPlayer,
}

impl ksni::Tray for LyraTray {
    fn id(&self) -> String {
        "lyra-music".into()
    }

    fn title(&self) -> String {
        "Lyra Music".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![ksni::Icon {
            width: ICON_SIZE,
            height: ICON_SIZE,
            data: ICON_ARGB.to_vec(),
        }]
    }

    /// Left click: show or hide the window.
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.sink)(BackendEvent::ToggleWindow);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let item = |label: &str, event: fn() -> BackendEvent| -> ksni::MenuItem<Self> {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |this: &mut Self| (this.sink)(event())),
                ..Default::default()
            }
            .into()
        };
        vec![
            StandardItem {
                label: "Play / Pause".into(),
                activate: Box::new(|this: &mut Self| {
                    let resumed = {
                        let p = this.player.lock_recover();
                        if p.is_playing() {
                            p.pause();
                            true
                        } else {
                            p.resume()
                        }
                    };
                    if !resumed {
                        (this.sink)(BackendEvent::Play);
                    }
                }),
                ..Default::default()
            }
            .into(),
            item("Previous Track", || BackendEvent::Previous),
            item("Next Track", || BackendEvent::Next),
            ksni::MenuItem::Separator,
            item("Show Window", || BackendEvent::ShowWindow),
            item("Quit", || BackendEvent::Quit),
        ]
    }
}

/// Keeps the tray icon registered; dropping it removes the icon.
pub struct TrayHandle(#[allow(dead_code)] ksni::blocking::Handle<LyraTray>);

/// Register the tray icon. `None` when the desktop has no tray host: the
/// caller must then quit when the window closes instead of hiding to a tray
/// that is not there.
pub fn create_tray(sink: EventSink, player: SharedPlayer) -> Option<TrayHandle> {
    match (LyraTray { sink, player }).spawn() {
        Ok(handle) => Some(TrayHandle(handle)),
        Err(e) => {
            log::warn!("system tray unavailable: {e}");
            None
        }
    }
}
