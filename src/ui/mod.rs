//! The window: everything here can be dropped and rebuilt from the
//! [`AppModel`], which is what happens when the window is closed to the tray
//! and shown again.

pub mod browse;
pub mod dialogs;
pub mod lyrics;
pub mod player_bar;
pub mod sidebar;
pub mod theme;
pub mod track_page;

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::assets::{Assets as KitAssets, icon_assets};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AssetSource, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle,
    Global, InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, ParentElement as _,
    PathPromptOptions, Pixels, Render, SharedString, Size, Styled as _, Subscription, Window,
    WindowBounds, div, px, size,
};

use crate::app::{AppEvent, AppModel, Lang, NoticeLevel, tr, trp};
use crate::backend::Backend;
use crate::i18n::Locale;
use crate::logic::keyboard::{KeyAction, KeyInput, map_key_to_action};
use crate::logic::reorder::Direction;
use crate::logic::reveal::ActiveView;

use browse::{AlbumList, ArtistList};
use lyrics::LyricsPanel;
use player_bar::{PlayerBar, PlayerBarEvent};
use sidebar::Sidebar;
use track_page::TrackPage;

icon_assets!(
    ExtraIcons,
    [
        SkipBack,
        SkipForward,
        Shuffle,
        Repeat,
        Repeat1,
        Volume,
        Volume1,
        Volume2,
        VolumeX,
        Music,
        Trash,
        Keyboard,
        Languages,
        ListMusic,
        Disc3,
        PictureInPicture2,
        MicVocal,
        CloudUpload,
        FolderPlus,
        X,
        Pencil,
    ]
);

/// The app's mark, drawn in the current text colour.
pub const LOGO_PATH: &str = "icons/lyra.svg";
const LOGO: &[u8] = include_bytes!("../../assets/lyra-glyph.svg");

/// The component library's default icons plus the player's own.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO_PATH {
            return Ok(Some(Cow::Borrowed(LOGO)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        KitAssets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = KitAssets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// An icon from the full catalogue (only those listed in [`ExtraIcons`] or
/// in the component defaults are bundled).
pub fn icon(name: gpui_kit::assets::IconName) -> Icon {
    Icon::new(name)
}

/// Run `work` on the background executor, then `done` on the view with its
/// result. Nothing happens if the view is gone by then.
pub fn run_bg<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    backend: Arc<Backend>,
    work: impl FnOnce(&Backend) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    let task = cx.background_spawn(async move { work(&backend) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        this.update(cx, |this, cx| done(this, result, cx)).ok();
    })
    .detach();
}

/// Ask for a folder, then scan it into the library and start watching it.
pub fn pick_folder(model: Entity<AppModel>, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |cx| match picked.await {
        Ok(Ok(Some(paths))) => {
            if let Some(folder) = paths.into_iter().next() {
                let folder = folder.to_string_lossy().into_owned();
                model.update(cx, |model, cx| model.scan_folder(folder, cx));
            }
        }
        Ok(Ok(None)) | Err(_) => {}
        Ok(Err(err)) => {
            model.update(cx, |_, cx| {
                AppModel::notify_critical("action.addFolder", &err, cx);
            });
        }
    })
    .detach();
}

pub const WINDOW_SIZE: Size<Pixels> = size(px(1024.), px(680.));
pub const WINDOW_MIN_SIZE: Size<Pixels> = size(px(420.), px(80.));
const MINI_SIZE: Size<Pixels> = size(px(420.), px(80.));
const SIDEBAR_WIDTH: Pixels = px(220.);
const PLAYER_HEIGHT: Pixels = px(80.);
const DRAG_POLL: Duration = Duration::from_millis(150);

/// Marks the notifications this app pushes, so each can be taken down by key.
struct NoticeTag;

const NOTICE_SHORT: Duration = Duration::from_secs(4);
const NOTICE_LONG: Duration = Duration::from_secs(8);

/// Where the window was when it last closed, so reopening it from the tray
/// puts it back.
#[derive(Default)]
pub struct LastBounds(pub Option<WindowBounds>);

impl Global for LastBounds {}

/// Note the window's place before it goes away. Mini mode is not a place to
/// come back to: the model reopens the window small on its own.
pub fn remember_bounds(window: &Window, cx: &mut App) {
    let mini = window.viewport_size().height <= MINI_SIZE.height;
    if !mini {
        cx.default_global::<LastBounds>().0 = Some(window.window_bounds());
    }
}

#[derive(Clone, Copy)]
enum Restore {
    Maximized,
    Fullscreen,
}

enum Page {
    Tracks(Entity<TrackPage>),
    Artists(Entity<ArtistList>),
    Albums(Entity<AlbumList>),
}

pub struct MainView {
    model: Entity<AppModel>,
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    player_bar: Entity<PlayerBar>,
    lyrics: Entity<LyricsPanel>,
    page: Page,
    shown_view: ActiveView,
    locale: Locale,
    mini: bool,
    normal_size: Size<Pixels>,
    /// What the window was before mini mode shrank it.
    restore: Option<Restore>,
    /// How many files are being dragged over the window, while they are.
    dragged_paths: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl MainView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let sidebar = cx.new(|cx| Sidebar::new(model.clone(), cx));
        let player_bar = cx.new(|cx| PlayerBar::new(model.clone(), window, cx));
        let lyrics = cx.new(|cx| LyricsPanel::new(model.clone(), cx));
        let shown_view = model.read(cx).active_view().clone();
        let page = Self::build_page(&model, &shown_view, window, cx);
        let subscriptions = vec![
            cx.observe_in(&model, window, Self::on_model_changed),
            cx.subscribe_in(&model, window, Self::on_app_event),
            cx.subscribe_in(&player_bar, window, |this, _, event, _, cx| match event {
                PlayerBarEvent::Reveal => this.reveal_playing(cx),
            }),
            cx.observe_keystrokes(|this, event, window, cx| {
                this.on_keystroke_in_dialog(&event.keystroke, window, cx);
            }),
        ];
        focus.focus(window, cx);
        let mut this = Self {
            model,
            focus,
            sidebar,
            player_bar,
            lyrics,
            page,
            shown_view,
            locale: cx.global::<Lang>().0,
            mini: false,
            normal_size: WINDOW_SIZE,
            restore: None,
            dragged_paths: None,
            _subscriptions: subscriptions,
        };
        // A window reopened from the tray while in mini mode starts small.
        this.sync_mini_mode(window, cx);
        window.on_window_should_close(cx, |window, cx| {
            remember_bounds(window, cx);
            true
        });
        // Notices raised while there was no window to show them in.
        let held = AppModel::window_opened(cx);
        if !held.is_empty() {
            cx.defer_in(window, |_, window, cx| {
                for (message, level, long) in held {
                    Self::show_notice(message, level, long, window, cx);
                }
            });
        }
        this
    }

    fn build_page(
        model: &Entity<AppModel>,
        view: &ActiveView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Page {
        match view {
            ActiveView::Artists => {
                Page::Artists(cx.new(|cx| ArtistList::new(model.clone(), window, cx)))
            }
            ActiveView::Albums => {
                Page::Albums(cx.new(|cx| AlbumList::new(model.clone(), window, cx)))
            }
            other => {
                Page::Tracks(cx.new(|cx| TrackPage::new(model.clone(), other.clone(), window, cx)))
            }
        }
    }

    fn on_model_changed(
        &mut self,
        model: Entity<AppModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = model.read(cx).active_view().clone();
        // A new language also means a new page: text fields keep the
        // placeholder they were created with.
        let locale = cx.global::<Lang>().0;
        if view != self.shown_view || locale != self.locale {
            self.page = Self::build_page(&self.model, &view, window, cx);
            self.shown_view = view;
            self.locale = locale;
        }
        self.sync_mini_mode(window, cx);
        cx.notify();
    }

    fn sync_mini_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mini = self.model.read(cx).mini_mode();
        if mini == self.mini {
            return;
        }
        self.mini = mini;
        // Mini mode stops drawing the page. Focus left on something inside
        // it would have no path for key presses, the shortcuts included.
        self.focus.focus(window, cx);
        if mini {
            let fullscreen = window.is_fullscreen();
            let maximized = window.is_maximized();
            self.restore = if fullscreen {
                Some(Restore::Fullscreen)
            } else if maximized {
                Some(Restore::Maximized)
            } else {
                self.normal_size = window.bounds().size;
                None
            };
            if fullscreen {
                window.toggle_fullscreen();
            }
            if maximized {
                window.zoom_window();
            }
            window.resize(MINI_SIZE);
        } else {
            window.resize(self.normal_size);
            match self.restore.take() {
                Some(Restore::Fullscreen) => window.toggle_fullscreen(),
                Some(Restore::Maximized) => window.zoom_window(),
                None => {}
            }
        }
        cx.notify();
    }

    #[allow(clippy::unused_self)] // the signature `subscribe_in` expects
    fn on_app_event(
        &mut self,
        _: &Entity<AppModel>,
        event: &AppEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let AppEvent::Notice {
            message,
            level,
            long,
        } = event
        {
            Self::show_notice(message.clone(), *level, *long, window, cx);
        }
    }

    fn show_notice(
        message: String,
        level: NoticeLevel,
        long: bool,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        static NEXT_KEY: AtomicUsize = AtomicUsize::new(0);
        let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
        let notification = match level {
            NoticeLevel::Warn => Notification::warning(message),
            NoticeLevel::Error => Notification::error(message),
        };
        // The kit hides every notification after the same five seconds;
        // these take their own time instead.
        window.push_notification(notification.id1::<NoticeTag>(key).autohide(false), cx);
        let shown_for = if long { NOTICE_LONG } else { NOTICE_SHORT };
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(shown_for).await;
                cx.update(|window, cx| window.remove_notification1::<NoticeTag>(key, cx))
                    .ok();
            })
            .detach();
    }

    fn reveal_playing(&mut self, cx: &mut Context<Self>) {
        let Some(track_id) = self.model.read(cx).current_track_id() else {
            return;
        };
        let listed = match &self.page {
            Page::Tracks(page) => page.read(cx).lists_track(track_id),
            Page::Artists(_) | Page::Albums(_) => false,
        };
        self.model
            .update(cx, |model, cx| model.reveal_playing(listed, cx));
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The page is hidden in Mini mode and covered by the lyrics panel:
        // focusing its search box would send every key to a field nobody
        // can see, shortcuts included.
        let model = self.model.read(cx);
        if model.mini_mode() || model.show_lyrics() {
            return;
        }
        match &self.page {
            Page::Tracks(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Page::Artists(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Page::Albums(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // With a dialog open the keystroke observer handles the shortcuts.
        if !window.has_active_dialog(cx) {
            self.handle_shortcut(&event.keystroke, window, cx);
        }
    }

    /// A dialog takes the focus, so key presses made while one is open never
    /// reach this view. The shortcuts still apply then, as they always have.
    fn on_keystroke_in_dialog(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            self.handle_shortcut(keystroke, window, cx);
        }
    }

    fn handle_shortcut(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_focused_input(cx) {
            return;
        }
        let in_dialog = window.has_active_dialog(cx);
        let modifiers = keystroke.modifiers;
        let input = KeyInput {
            key: keystroke.key.as_str(),
            ctrl: modifiers.control || modifiers.platform,
            shift: modifiers.shift,
            alt: modifiers.alt,
        };

        // Ctrl+Shift+↑/↓ moves the playlist on screen up or down the sidebar.
        if input.ctrl && input.shift && matches!(input.key, "up" | "down") {
            if let ActiveView::Playlist(id) = self.shown_view {
                let direction = if input.key == "up" {
                    Direction::Up
                } else {
                    Direction::Down
                };
                self.model
                    .update(cx, |model, cx| model.move_playlist(id, direction, cx));
                cx.stop_propagation();
            }
            return;
        }

        let Some(action) = map_key_to_action(input) else {
            return;
        };
        // Escape and Space belong to the dialog (Space presses its focused
        // button); the shortcuts dialog leaves only `?`.
        if in_dialog
            && (matches!(action, KeyAction::Dismiss | KeyAction::PlayPause)
                || (action != KeyAction::ShowShortcuts && dialogs::shortcuts_showing(window, cx)))
        {
            return;
        }
        cx.stop_propagation();
        match action {
            KeyAction::ShowShortcuts => dialogs::open_shortcuts(window, cx),
            KeyAction::FocusSearch => self.focus_search(window, cx),
            KeyAction::RevealPlaying => self.reveal_playing(cx),
            other => self.model.update(cx, |model, cx| match other {
                KeyAction::PlayPause => model.toggle_play_pause(cx),
                KeyAction::SeekBack => model.seek_by(false, cx),
                KeyAction::SeekForward => model.seek_by(true, cx),
                KeyAction::VolumeUp => model.change_volume(true, cx),
                KeyAction::VolumeDown => model.change_volume(false, cx),
                KeyAction::Next => model.next(cx),
                KeyAction::Previous => model.prev(cx),
                KeyAction::Shuffle => model.toggle_shuffle(cx),
                KeyAction::Repeat => model.cycle_repeat(cx),
                KeyAction::MiniToggle => model.toggle_mini_mode(cx),
                KeyAction::LyricsToggle => {
                    if !model.mini_mode() {
                        model.toggle_lyrics(cx);
                    }
                }
                KeyAction::Dismiss => model.dismiss(cx),
                KeyAction::ShowShortcuts | KeyAction::FocusSearch | KeyAction::RevealPlaying => {}
            }),
        }
    }

    fn on_files_dragged(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = event.drag(cx).paths().len();
        if self.dragged_paths == Some(count) {
            return;
        }
        let was_idle = self.dragged_paths.is_none();
        self.dragged_paths = Some(count);
        cx.notify();
        if was_idle {
            // Nothing tells the view that the drag left the window.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(DRAG_POLL).await;
                    let done = this.update(cx, |this, cx| {
                        if cx.has_active_drag() {
                            return false;
                        }
                        this.dragged_paths = None;
                        cx.notify();
                        true
                    });
                    if done.unwrap_or(true) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn on_files_dropped(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        self.dragged_paths = None;
        cx.notify();
        let paths: Vec<String> = paths
            .paths()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.model.update(cx, |model, cx| {
            if paths.is_empty() {
                log::warn!("Drop received without any path");
                AppModel::notify_warning("error.dropNoPaths", cx);
            } else {
                model.import_paths(paths, cx);
            }
        });
    }

    fn render_drop_overlay(&self, count: usize, cx: &Context<Self>) -> impl IntoElement {
        let title = match self.model.read(cx).drop_target_playlist() {
            Some(playlist) => trp(cx, "drop.titlePlaylist", &[("name", playlist.name.clone())]),
            None => tr(cx, "drop.title"),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::rgba(0x0f0f_23d9))
            .child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .p_12()
                    .border_2()
                    .border_dashed()
                    .border_color(theme::accent())
                    .rounded_2xl()
                    .child(
                        icon(gpui_kit::assets::IconName::CloudUpload)
                            .size_12()
                            .text_color(theme::accent()),
                    )
                    .child(div().text_xl().font_bold().child(title))
                    .child(div().text_sm().text_color(theme::text_muted()).child(trp(
                        cx,
                        "drop.itemCount",
                        &[("count", count.to_string())],
                    ))),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Whatever had the focus may be gone (a page that was replaced, a
        // closed text field); without a focused element no key reaches the
        // shortcuts. Never take the focus from something that has it.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let model = self.model.read(cx);
        let mini = model.mini_mode();
        let show_lyrics = model.show_lyrics() && !mini;
        let page = match &self.page {
            Page::Tracks(page) => page.clone().into_any_element(),
            Page::Artists(page) => page.clone().into_any_element(),
            Page::Albums(page) => page.clone().into_any_element(),
        };

        v_flex()
            .id("main")
            .key_context("Lyra")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme::background())
            .text_color(theme::text())
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drag_move(cx.listener(Self::on_files_dragged))
            .on_drop(cx.listener(Self::on_files_dropped))
            .when(!mini, |this| {
                this.child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_start()
                        .child(
                            div()
                                .w(SIDEBAR_WIDTH)
                                .h_full()
                                .flex_none()
                                .child(self.sidebar.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .relative()
                                .overflow_hidden()
                                .child(page)
                                .when(show_lyrics, |this| {
                                    this.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .bg(theme::background())
                                            .child(self.lyrics.clone()),
                                    )
                                }),
                        ),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .when(mini, gpui_kit::Styled::flex_1)
                    .when(!mini, |this| this.h(PLAYER_HEIGHT))
                    .child(self.player_bar.clone()),
            )
            .when_some(
                self.dragged_paths.filter(|_| cx.has_active_drag()),
                |this, count| this.child(self.render_drop_overlay(count, cx)),
            )
    }
}
