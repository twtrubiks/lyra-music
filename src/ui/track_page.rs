//! A page that is a list of tracks: the library, a playlist, one artist, one
//! album, or the most played. They differ in where the tracks come from and
//! in a few abilities (sorting, reordering, editing tags).

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, Empty, Entity,
    FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ObjectFit,
    ParentElement as _, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, UniformListScrollHandle, Window, div, img, px,
    relative, uniform_list,
};

use crate::app::{AppEvent, AppModel, tr, trp};
use crate::backend::Backend;
use crate::error::AppError;
use crate::logic::columns::{
    COLUMN_COUNT, DURATION_COLUMN, MIN_WIDTHS, TITLE_COLUMN, display_widths, resize_column_pair,
    toggle_column, visible_columns,
};
use crate::logic::format::{
    filter_tracks, format_duration, format_file_size, format_total_duration,
};
use crate::logic::keyboard::{DeleteAction, KeyInput, map_track_list_delete_key};
use crate::logic::reorder::{Direction, move_selected};
use crate::logic::reveal::ActiveView;
use crate::logic::selection::{
    Selection, extend_selection_down, extend_selection_up, move_focus_down, move_focus_up,
    remove_from_selection, resolve_context_click, select_all, select_range, select_single,
    selected_in_order, toggle_single,
};
use crate::logic::sorting::{SortColumn, SortDirection, sort_tracks, toggle_sort};
use crate::models::track::Track;
use crate::ui::{dialogs, icon, run_bg, theme};

const ROW_HEIGHT: f32 = 37.;
const MOST_PLAYED_LIMIT: i64 = 50;

const HEADERS: [(&str, SortColumn); COLUMN_COUNT] = [
    ("trackList.columnTitle", SortColumn::Title),
    ("trackList.columnArtist", SortColumn::Artist),
    ("trackList.columnAlbum", SortColumn::Album),
    ("trackList.columnPlays", SortColumn::PlayCount),
    ("trackList.columnDuration", SortColumn::DurationSecs),
];

/// Tracks being dragged out of a list (onto a playlist in the sidebar).
#[derive(Clone)]
pub struct DraggedTracks {
    pub ids: Rc<[i64]>,
    label: SharedString,
}

impl Render for DraggedTracks {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(theme::popover())
            .border_1()
            .border_color(theme::accent())
            .text_sm()
            .text_color(theme::text())
            .child(self.label.clone())
    }
}

/// The edge between two columns being dragged.
#[derive(Clone, Copy)]
struct ColumnResize {
    left: usize,
    right: usize,
}

impl Render for ColumnResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct TrackPage {
    model: Entity<AppModel>,
    kind: ActiveView,
    /// Everything the page could list, before the search filter.
    base: Vec<Track>,
    /// What is listed, in display order.
    shown: Rc<Vec<Track>>,
    ids: Rc<Vec<i64>>,
    selection: Selection,
    search: Option<Entity<InputState>>,
    query: String,
    loading: bool,
    /// A background load just landed; a pending reveal is served on the next render.
    reveal_after_load: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl TrackPage {
    pub fn new(
        model: Entity<AppModel>,
        kind: ActiveView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = vec![
            cx.observe_in(&model, window, |this, _, window, cx| {
                this.serve_reveal(window, cx);
                cx.notify();
            }),
            cx.subscribe(&model, Self::on_app_event),
        ];
        let searchable = matches!(kind, ActiveView::Library | ActiveView::Playlist(_));
        let search = searchable.then(|| {
            let placeholder = tr(cx, "library.searchTracks");
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            subscriptions.push(cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = input.read(cx).value().to_string();
                    this.refresh_shown(cx);
                }
            }));
            input
        });
        let mut this = Self {
            model,
            kind,
            base: Vec::new(),
            shown: Rc::new(Vec::new()),
            ids: Rc::new(Vec::new()),
            selection: Selection::default(),
            search,
            query: String::new(),
            loading: true,
            reveal_after_load: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this.serve_reveal(window, cx);
        this
    }

    // ── What the page is ────────────────────────────────────────────────

    fn playlist_id(&self) -> Option<i64> {
        match self.kind {
            ActiveView::Playlist(id) => Some(id),
            _ => None,
        }
    }

    fn sortable(&self) -> bool {
        self.kind == ActiveView::Library
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// A playlist's order can be changed, but not through a filtered view.
    fn reorderable(&self) -> bool {
        self.playlist_id().is_some() && !self.searching()
    }

    #[must_use]
    pub fn lists_track(&self, track_id: i64) -> bool {
        self.ids.contains(&track_id)
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.search {
            search.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    // ── Loading ─────────────────────────────────────────────────────────

    fn reload(&mut self, cx: &mut Context<Self>) {
        type Load = Box<dyn FnOnce(&Backend) -> Result<Vec<Track>, AppError> + Send>;
        let (load, action): (Load, &'static str) = match self.kind.clone() {
            ActiveView::Library | ActiveView::Artists | ActiveView::Albums => {
                self.base = self.model.read(cx).tracks().to_vec();
                self.loading = false;
                self.refresh_shown(cx);
                return;
            }
            ActiveView::Playlist(id) => (
                Box::new(move |backend| backend.get_playlist_tracks(id)),
                "action.loadPlaylistTracks",
            ),
            ActiveView::ArtistDetail { artist } => (
                Box::new(move |backend| backend.get_tracks_by_artist(&artist)),
                "action.loadArtistTracks",
            ),
            ActiveView::AlbumDetail { album, artist } => (
                Box::new(move |backend| backend.get_tracks_by_album(&album, &artist)),
                "action.loadAlbumTracks",
            ),
            ActiveView::MostPlayed => (
                Box::new(|backend| backend.get_most_played_tracks(MOST_PLAYED_LIMIT)),
                "action.loadMostPlayed",
            ),
        };
        let backend = self.model.read(cx).backend();
        run_bg(cx, backend, load, move |this, result, cx| {
            this.loading = false;
            this.reveal_after_load = true;
            match result {
                Ok(tracks) => this.base = tracks,
                Err(err) => {
                    this.model
                        .update(cx, |_, cx| AppModel::notify_critical(action, &err, cx));
                }
            }
            this.refresh_shown(cx);
        });
    }

    /// Recompute what is listed. The selection survives only while the list
    /// is the same sequence of tracks.
    fn refresh_shown(&mut self, cx: &mut Context<Self>) {
        let filtered = filter_tracks(&self.base, &self.query);
        let shown = if self.sortable() {
            sort_tracks(&filtered, self.model.read(cx).settings().sort)
        } else {
            filtered
        };
        let ids: Vec<i64> = shown.iter().map(|t| t.id).collect();
        if *self.ids != ids {
            self.selection = Selection::default();
            self.ids = Rc::new(ids);
        }
        self.shown = Rc::new(shown);
        cx.notify();
    }

    fn on_app_event(&mut self, _: Entity<AppModel>, event: &AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::TracksChanged => self.reload(cx),
            AppEvent::TracksRemoved(ids) => {
                self.base.retain(|t| !ids.contains(&t.id));
                self.refresh_shown(cx);
            }
            AppEvent::PlaylistTracksChanged(id) if self.playlist_id() == Some(*id) => {
                self.reload(cx);
            }
            _ => {}
        }
    }

    /// Scroll to and select the track a reveal request asks for, once it is
    /// listed. A search that hides it is cleared.
    fn serve_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.model.read(cx).reveal_request() else {
            return;
        };
        if !self.lists_track(request.track_id)
            && self.searching()
            && self.base.iter().any(|t| t.id == request.track_id)
        {
            self.query.clear();
            if let Some(search) = &self.search {
                search.update(cx, |state, cx| state.set_value("", window, cx));
            }
            self.refresh_shown(cx);
        }
        let Some(index) = self.ids.iter().position(|id| *id == request.track_id) else {
            return;
        };
        self.selection = select_single(&self.ids, index);
        self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        self.focus.focus(window, cx);
        self.model.update(cx, |model, _| model.clear_reveal());
        cx.notify();
    }

    // ── Actions ─────────────────────────────────────────────────────────

    fn selected_tracks(&self) -> Vec<Track> {
        self.shown
            .iter()
            .filter(|t| self.selection.selected.contains(&t.id))
            .cloned()
            .collect()
    }

    fn play(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(track_id) = self.ids.get(index).copied() else {
            return;
        };
        let list = self.shown.as_ref().clone();
        let source = self.playlist_id();
        self.model.update(cx, |model, cx| {
            model.start_playing(track_id, list, source, cx);
        });
    }

    fn play_all(&mut self, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.playlist_id() else {
            return;
        };
        let tracks = self.base.clone();
        self.model.update(cx, |model, cx| {
            model.resume_playlist(playlist_id, tracks, cx);
        });
    }

    /// "Remove": out of the playlist on a playlist page, out of the library
    /// elsewhere. `trash` also moves the files to the trash.
    fn delete_selected(&mut self, trash: bool, cx: &mut Context<Self>) {
        let selected = self.selected_tracks();
        if selected.is_empty() {
            return;
        }
        let ids: HashSet<i64> = selected.iter().map(|t| t.id).collect();
        self.selection = remove_from_selection(&self.selection, &ids);
        let playlist_id = self.playlist_id().filter(|_| !trash);
        self.model.update(cx, |model, cx| match playlist_id {
            Some(playlist_id) => {
                model.remove_from_playlist(playlist_id, ids.into_iter().collect(), cx);
            }
            None => model.delete_tracks(selected, trash, cx),
        });
        cx.notify();
    }

    fn can_move(&self, direction: Direction) -> bool {
        let edge = match direction {
            Direction::Up => self.ids.first(),
            Direction::Down => self.ids.last(),
        };
        self.reorderable()
            && !self.selection.selected.is_empty()
            && edge.is_some_and(|id| !self.selection.selected.contains(id))
    }

    fn move_selected(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.playlist_id().filter(|_| self.reorderable()) else {
            return;
        };
        let Some(order) = move_selected(&self.ids, &self.selection.selected, direction) else {
            return;
        };
        self.base
            .sort_by_key(|t| order.iter().position(|id| *id == t.id));
        // Same tracks in a new order: keep the selection, move its cursor.
        let selected = std::mem::take(&mut self.selection.selected);
        self.ids = Rc::new(order.clone());
        self.shown = Rc::new(self.base.clone());
        self.selection = Selection {
            anchor: None,
            focused: self.ids.iter().position(|id| selected.contains(id)),
            selected,
        };
        self.model.update(cx, |model, cx| {
            model.reorder_playlist(playlist_id, order, cx);
        });
        cx.notify();
    }

    fn add_selected_to_playlist(&mut self, playlist_id: i64, cx: &mut Context<Self>) {
        let ids = selected_in_order(&self.ids, &self.selection);
        self.model.update(cx, |model, cx| {
            model.add_to_playlist(playlist_id, ids, false, cx);
        });
    }

    fn open_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.selected.len() != 1 {
            return;
        }
        let Some(track_id) = self.selection.selected.iter().next().copied() else {
            return;
        };
        // Tags are not edited from a playlist page.
        let editable = self.playlist_id().is_none();
        dialogs::open_properties(&self.model, track_id, editable, window, cx);
    }

    fn sort_by(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        if !self.sortable() {
            return;
        }
        self.model.update(cx, |model, cx| {
            let next = toggle_sort(model.settings().sort, column);
            model.update_settings(cx, |settings| settings.sort = next);
        });
        self.refresh_shown(cx);
    }

    // ── Mouse and keyboard ──────────────────────────────────────────────

    fn on_row_click(
        &mut self,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.ids.len() {
            return;
        }
        self.focus.focus(window, cx);
        if event.click_count() >= 2 {
            self.play(index, cx);
            return;
        }
        let modifiers = event.modifiers();
        self.selection = if modifiers.shift {
            select_range(&self.selection, &self.ids, index)
        } else if modifiers.control || modifiers.platform {
            toggle_single(&self.selection, &self.ids, index)
        } else {
            select_single(&self.ids, index)
        };
        cx.notify();
    }

    fn on_row_context(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.ids.len() {
            return;
        }
        self.focus.focus(window, cx);
        self.selection = resolve_context_click(&self.selection, &self.ids, index);
        cx.notify();
    }

    fn scroll_to_focused(&self) {
        if let Some(index) = self.selection.focused {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let ctrl = modifiers.control || modifiers.platform;
        let input = KeyInput {
            key: keystroke.key.as_str(),
            ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt,
        };
        if self.ids.is_empty() {
            return;
        }

        if let Some(action) = map_track_list_delete_key(input) {
            self.delete_selected(action == DeleteAction::Trash, cx);
            cx.stop_propagation();
            return;
        }
        let handled = match (input.key, ctrl, input.shift) {
            ("a", true, false) => {
                self.selection = select_all(&self.ids);
                true
            }
            ("up" | "down", true, true) if self.reorderable() => {
                let direction = if input.key == "up" {
                    Direction::Up
                } else {
                    Direction::Down
                };
                self.move_selected(direction, cx);
                self.scroll_to_focused();
                true
            }
            // In a playlist these keys are about its tracks while the list
            // has the focus. They cannot be moved during a search; letting
            // the key through would move the playlist itself in the sidebar.
            ("up" | "down", true, true) if self.playlist_id().is_some() => true,
            ("down", false, shift) => {
                self.selection = if shift {
                    extend_selection_down(&self.selection, &self.ids)
                } else {
                    move_focus_down(&self.selection, &self.ids)
                };
                self.scroll_to_focused();
                true
            }
            ("up", false, shift) => {
                self.selection = if shift {
                    extend_selection_up(&self.selection, &self.ids)
                } else {
                    move_focus_up(&self.selection, &self.ids)
                };
                self.scroll_to_focused();
                true
            }
            ("enter", _, _) => {
                if let Some(index) = self.selection.focused {
                    self.play(index, cx);
                }
                true
            }
            ("home", _, _) => {
                self.selection = select_single(&self.ids, 0);
                self.scroll_to_focused();
                true
            }
            ("end", _, _) => {
                self.selection = select_single(&self.ids, self.ids.len() - 1);
                self.scroll_to_focused();
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_column_resize(
        &mut self,
        event: &DragMoveEvent<ColumnResize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ColumnResize { left, right } = *event.drag(cx);
        let width = event.bounds.size.width;
        if width <= px(0.) {
            return;
        }
        let pointer = (event.event.position.x - event.bounds.left()) / width;
        self.model.update(cx, |model, cx| {
            let settings = model.settings();
            let shown = visible_columns(&settings.column_visibility);
            let fractions = display_widths(&settings.column_widths, &settings.column_visibility);
            let widths = settings.column_widths;
            // Stored widths of the visible columns sum to `scale`; on screen
            // they are stretched to fill the row.
            let scale: f32 = shown.iter().map(|&i| widths[i]).sum();
            let before: f32 = shown
                .iter()
                .zip(&fractions)
                .take_while(|(col, _)| **col != left)
                .map(|(_, fraction)| *fraction)
                .sum();
            let wanted_left = (pointer - before) * scale;
            let (new_left, new_right) = resize_column_pair(
                widths[left],
                widths[right],
                wanted_left - widths[left],
                MIN_WIDTHS[left] * scale,
                MIN_WIDTHS[right] * scale,
            );
            if (new_left - widths[left]).abs() > f32::EPSILON {
                model.update_settings(cx, |settings| {
                    settings.column_widths[left] = new_left;
                    settings.column_widths[right] = new_right;
                });
            }
        });
        cx.notify();
    }

    // ── Menus ───────────────────────────────────────────────────────────

    fn build_row_menu(
        &self,
        menu: PopupMenu,
        view: &Entity<Self>,
        window: &mut Window,
        cx: &App,
    ) -> PopupMenu {
        let count = self.selection.selected.len();
        if count == 0 {
            return menu;
        }
        let counted = |label: String| {
            if count > 1 {
                format!("{label} ({count})")
            } else {
                label
            }
        };
        let mut menu = menu;
        let playlists = self.model.read(cx).playlists();
        if !playlists.is_empty() {
            menu = menu.label(tr(cx, "trackList.addToPlaylist"));
            for playlist in playlists {
                let id = playlist.id;
                menu = menu.item(
                    PopupMenuItem::new(playlist.name.clone())
                        .icon(icon(Lucide::ListMusic))
                        .on_click(window.listener_for(view, move |this, _, _, cx| {
                            this.add_selected_to_playlist(id, cx);
                        })),
                );
            }
            menu = menu.separator();
        }
        if self.playlist_id().is_some() {
            for (key, arrow, direction) in [
                ("common.moveUp", "↑", Direction::Up),
                ("common.moveDown", "↓", Direction::Down),
            ] {
                menu = menu.item(
                    PopupMenuItem::new(format!("{}   Ctrl+Shift+{arrow}", tr(cx, key)))
                        .disabled(!self.can_move(direction))
                        .on_click(window.listener_for(view, move |this, _, _, cx| {
                            this.move_selected(direction, cx);
                        })),
                );
            }
            menu = menu.separator();
        }
        menu.item(
            PopupMenuItem::new(format!("{}   Delete", counted(tr(cx, "common.remove"))))
                .icon(IconName::Minus)
                .on_click(window.listener_for(view, |this, _, _, cx| {
                    this.delete_selected(false, cx);
                })),
        )
        .item(
            PopupMenuItem::new(format!(
                "{}   Shift+Delete",
                counted(tr(cx, "trackList.trash"))
            ))
            .icon(icon(Lucide::Trash))
            .danger()
            .on_click(window.listener_for(view, |this, _, _, cx| {
                this.delete_selected(true, cx);
            })),
        )
        .separator()
        .item(
            PopupMenuItem::new(tr(cx, "common.properties"))
                .icon(IconName::Info)
                .disabled(count != 1)
                .on_click(window.listener_for(view, |this, _, window, cx| {
                    this.open_properties(window, cx);
                })),
        )
    }

    /// The column checklist. The kit closes a menu on every item click, so
    /// each row takes the click itself: several columns can be switched in
    /// one go, and the tick follows the setting while the menu stays open.
    fn build_column_menu(menu: PopupMenu, model: &Entity<AppModel>, cx: &App) -> PopupMenu {
        let mut menu = menu.label(tr(cx, "trackList.columns"));
        for (col, (key, _)) in HEADERS.iter().enumerate() {
            let label = tr(cx, key);
            let locked = col == TITLE_COLUMN;
            let model = model.clone();
            menu = menu.item(
                PopupMenuItem::element(move |_, cx| {
                    let shown = model.read(cx).settings().column_visibility[col];
                    let model = model.clone();
                    h_flex()
                        .id(("column", col))
                        .w_full()
                        .gap_2()
                        .child(div().w_4().when(shown, |this| {
                            this.child(gpui_kit::component::Icon::new(IconName::Check).small())
                        }))
                        .child(label.clone())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            if locked {
                                return;
                            }
                            model.update(cx, |model, cx| {
                                model.update_settings(cx, |settings| {
                                    settings.column_visibility =
                                        toggle_column(settings.column_visibility, col);
                                });
                            });
                            window.refresh();
                        })
                })
                .disabled(locked),
            );
        }
        menu
    }

    // ── Rendering ───────────────────────────────────────────────────────

    #[allow(clippy::too_many_lines)]
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let count = trp(
            cx,
            "common.trackCount",
            &[("count", self.base.len().to_string())],
        );
        let count_label = div()
            .text_sm()
            .text_color(theme::text_muted())
            .child(count.clone());
        let title = |text: String| div().text_xl().font_bold().truncate().child(text);
        let back = |view: ActiveView, label: String, cx: &mut Context<Self>| {
            Button::new("back")
                .ghost()
                .icon(IconName::ArrowLeft)
                .tooltip(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let view = view.clone();
                    this.model
                        .update(cx, |model, cx| model.set_active_view(view, cx));
                }))
        };

        let row = h_flex().gap_3().px_5().py_4().flex_none();
        let row = match &self.kind {
            ActiveView::Library | ActiveView::Artists | ActiveView::Albums => {
                row.child(title(tr(cx, "sidebar.allMusic")))
            }
            ActiveView::MostPlayed => row
                .child(title(tr(cx, "sidebar.mostPlayed")))
                .child(count_label),
            ActiveView::Playlist(id) => {
                let name = model.playlist(*id).map_or_default(|pl| pl.name.clone());
                row.child(title(name)).child(
                    Button::new("play-all")
                        .primary()
                        .small()
                        .icon(IconName::Play)
                        .label(tr(cx, "playlist.play"))
                        .tooltip(tr(cx, "playlist.resumeHint"))
                        .disabled(self.base.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
                )
            }
            ActiveView::ArtistDetail { artist } => {
                let label = tr(cx, "browse.backToArtists");
                row.child(back(ActiveView::Artists, label, cx))
                    .child(title(artist.clone()))
                    .child(count_label)
            }
            ActiveView::AlbumDetail { album, artist } => {
                let label = tr(cx, "browse.backToAlbums");
                let cover = self.base.iter().find_map(|t| t.cover_art_path.clone());
                row.child(back(ActiveView::Albums, label, cx))
                    .child(
                        div()
                            .size(px(96.))
                            .flex_none()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(theme::cover_placeholder())
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|this| match cover {
                                Some(path) => this.child(
                                    img(PathBuf::from(path))
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .with_fallback(|| {
                                            icon(Lucide::Disc3)
                                                .size_10()
                                                .text_color(theme::text_faint())
                                                .into_any_element()
                                        }),
                                ),
                                None => this.child(
                                    icon(Lucide::Disc3)
                                        .size_10()
                                        .text_color(theme::text_faint()),
                                ),
                            }),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(title(album.clone()))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::text_secondary())
                                    .child(artist.clone()),
                            )
                            .child(div().text_xs().text_color(theme::text_muted()).child(count)),
                    )
            }
        };
        row.child(div().flex_1())
            .when_some(self.search.as_ref(), |this, search| {
                this.child(
                    div().w(px(240.)).flex_none().child(
                        Input::new(search)
                            .prefix(gpui_kit::component::Icon::new(IconName::Search).small())
                            .cleanable(true),
                    ),
                )
            })
    }

    fn render_column_header(
        &self,
        shown: &[usize],
        widths: &[f32],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sort = self.model.read(cx).settings().sort;
        let sortable = self.sortable();
        let model = self.model.clone();
        h_flex()
            .id("column-header")
            .w_full()
            .h(px(34.))
            .flex_none()
            .border_b_1()
            .border_color(theme::border())
            .text_xs()
            .font_semibold()
            .text_color(theme::text_muted())
            .on_drag_move(cx.listener(Self::on_column_resize))
            .children(shown.iter().enumerate().map(|(pos, &col)| {
                let (key, column) = HEADERS[col];
                let sorted = sortable && sort.column == column;
                let indicator = match (sorted, sort.direction) {
                    (false, _) => "",
                    (true, SortDirection::Asc) => " ▲",
                    (true, SortDirection::Desc) => " ▼",
                };
                let next = shown.get(pos + 1).copied();
                h_flex()
                    .id(("column", col))
                    .relative()
                    .h_full()
                    .w(relative(widths[pos]))
                    .px_3()
                    .when(col == DURATION_COLUMN, gpui_kit::Styled::justify_end)
                    .when(sorted, |this| this.text_color(theme::accent()))
                    .when(sortable, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.text_color(theme::text()))
                            .on_click(cx.listener(move |this, _, _, cx| this.sort_by(column, cx)))
                    })
                    .child(
                        div()
                            .truncate()
                            .child(format!("{}{indicator}", tr(cx, key).to_uppercase())),
                    )
                    .when_some(next, |this, right| {
                        this.child(
                            div()
                                .id(("resize", col))
                                .absolute()
                                .top_0()
                                .right(px(-3.))
                                .w(px(7.))
                                .h_full()
                                .cursor_col_resize()
                                .hover(|style| style.bg(theme::accent_wash(0x80)))
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .on_drag(ColumnResize { left: col, right }, |drag, _, _, cx| {
                                    cx.new(|_| *drag)
                                }),
                        )
                    })
            }))
            .context_menu(move |menu, _, cx| Self::build_column_menu(menu, &model, cx))
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let current = model.current_track_id();
        let settings = model.settings();
        let shown_columns = visible_columns(&settings.column_visibility);
        let widths = display_widths(&settings.column_widths, &settings.column_visibility);
        // One shared payload for every selected row: dragging any of them
        // carries the whole selection.
        let selected_ids: Rc<[i64]> = selected_in_order(&self.ids, &self.selection).into();
        let selected_label: SharedString = trp(
            cx,
            "common.trackCount",
            &[("count", selected_ids.len().to_string())],
        )
        .into();
        let tracks = Rc::clone(&self.shown);

        range
            .filter_map(|index| {
                let track = tracks.get(index)?;
                let selected = self.selection.selected.contains(&track.id);
                let focused = self.selection.focused == Some(index);
                let active = current == Some(track.id);
                let dragged = if selected && selected_ids.len() > 1 {
                    DraggedTracks {
                        ids: Rc::clone(&selected_ids),
                        label: selected_label.clone(),
                    }
                } else {
                    DraggedTracks {
                        ids: Rc::from([track.id]),
                        label: track.title.clone().into(),
                    }
                };
                let cells = shown_columns.iter().zip(&widths).map(|(&col, &width)| {
                    let text = match col {
                        0 => track.title.clone(),
                        1 => track.artist.clone(),
                        2 => track.album.clone(),
                        3 if track.play_count > 0 => track.play_count.to_string(),
                        3 => String::new(),
                        _ => format_duration(track.duration_secs),
                    };
                    div()
                        .w(relative(width))
                        .px_3()
                        .truncate()
                        .when(col == TITLE_COLUMN, StyledExt::font_medium)
                        .when(col != TITLE_COLUMN && !active, |this| {
                            this.text_color(theme::text_secondary())
                        })
                        .when(col == DURATION_COLUMN, gpui_kit::Styled::text_right)
                        .child(text)
                });
                Some(
                    h_flex()
                        .id(("track", index))
                        .w_full()
                        .h(px(ROW_HEIGHT))
                        .text_sm()
                        .border_1()
                        .border_color(if focused {
                            theme::accent_wash(0x66)
                        } else {
                            gpui_kit::rgba(0)
                        })
                        .when(active, |this| this.text_color(theme::accent()))
                        .map(|this| {
                            if selected {
                                this.bg(theme::accent_wash(0x33))
                            } else {
                                this.hover(|style| style.bg(theme::row_hover()))
                            }
                        })
                        .on_click(cx.listener(move |this, event, window, cx| {
                            this.on_row_click(index, event, window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                this.on_row_context(index, window, cx);
                            }),
                        )
                        .on_drag(dragged, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        .children(cells)
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_empty(&self, cx: &Context<Self>) -> impl IntoElement {
        let (message, hint) = if self.loading {
            (tr(cx, "common.loading"), None)
        } else if self.kind == ActiveView::MostPlayed {
            (tr(cx, "browse.noPlayHistory"), None)
        } else {
            (tr(cx, "library.empty"), Some(tr(cx, "library.emptyHint")))
        };
        // Keeps the list's focus handle in the window when the last track
        // goes: a focused handle that is not drawn swallows every key, the
        // global shortcuts included.
        v_flex()
            .track_focus(&self.focus)
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme::text_muted())
            .child(message)
            .when_some(hint, |this, hint| {
                this.child(div().text_sm().text_color(theme::text_faint()).child(hint))
            })
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let count = self.shown.len();
        let duration: f64 = self.shown.iter().map(|t| t.duration_secs).sum();
        let bytes: i64 = self.shown.iter().map(|t| t.file_size_bytes).sum();
        let separator = || div().text_color(theme::text_faint()).child("|");
        h_flex()
            .flex_none()
            .gap_2()
            .px_5()
            .py_1p5()
            .border_t_1()
            .border_color(theme::border())
            .text_xs()
            .text_color(theme::text_muted())
            .child(trp(
                cx,
                "common.trackCount",
                &[("count", count.to_string())],
            ))
            .child(separator())
            .child(format_total_duration(duration))
            .child(separator())
            .child(format_file_size(bytes))
    }
}

impl Render for TrackPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.reveal_after_load) {
            self.serve_reveal(window, cx);
        }
        let settings = self.model.read(cx).settings();
        let shown_columns = visible_columns(&settings.column_visibility);
        let widths = display_widths(&settings.column_widths, &settings.column_visibility);
        let view = cx.entity();

        v_flex()
            .size_full()
            .child(self.render_header(cx))
            .map(|this| {
                if self.shown.is_empty() {
                    return this.child(self.render_empty(cx));
                }
                this.child(
                    v_flex()
                        .id("track-table")
                        .key_context("TrackList")
                        .track_focus(&self.focus)
                        .flex_1()
                        .min_h_0()
                        .on_key_down(cx.listener(Self::on_key_down))
                        .child(self.render_column_header(&shown_columns, &widths, cx))
                        .child(
                            div()
                                .id("track-rows")
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    uniform_list(
                                        "tracks",
                                        self.shown.len(),
                                        cx.processor(Self::render_rows),
                                    )
                                    .track_scroll(&self.scroll)
                                    .size_full(),
                                )
                                .vertical_scrollbar(&self.scroll)
                                .context_menu(move |menu, window, cx| {
                                    view.read(cx).build_row_menu(menu, &view, window, cx)
                                }),
                        ),
                )
                .child(self.render_status(cx))
            })
    }
}
