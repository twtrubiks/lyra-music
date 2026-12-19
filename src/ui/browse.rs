//! Browsing by artist and by album.

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Subscription, UniformListScrollHandle, Window, div, img, px, uniform_list,
};

use crate::app::{AppEvent, AppModel, tr, trp};
use crate::backend::Backend;
use crate::logic::reveal::ActiveView;
use crate::models::browse::{AlbumSummary, ArtistSummary};
use crate::ui::{icon, run_bg, theme};

const ARTIST_ROW_HEIGHT: f32 = 60.;

fn search_input<V: 'static>(
    placeholder_key: &str,
    on_change: fn(&mut V, String, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> (Entity<InputState>, Subscription) {
    let placeholder = tr(cx, placeholder_key);
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            let query = input.read(cx).value().to_string();
            on_change(this, query, cx);
        }
    });
    (input, subscription)
}

fn page_header(title: String, search: &Entity<InputState>) -> impl IntoElement {
    h_flex()
        .flex_none()
        .gap_3()
        .px_5()
        .py_4()
        .child(div().text_xl().font_bold().child(title))
        .child(div().flex_1())
        .child(
            div().w(px(240.)).flex_none().child(
                Input::new(search)
                    .prefix(Icon::new(IconName::Search).small())
                    .cleanable(true),
            ),
        )
}

fn centered_note(text: String) -> impl IntoElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme::text_muted())
        .child(text)
}

fn matches(haystack: &str, query: &str) -> bool {
    haystack.to_lowercase().contains(&query.to_lowercase())
}

// ── Artists ─────────────────────────────────────────────────────────────

pub struct ArtistList {
    model: Entity<AppModel>,
    artists: Vec<ArtistSummary>,
    shown: Vec<ArtistSummary>,
    search: Entity<InputState>,
    query: String,
    loading: bool,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ArtistList {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (search, search_subscription) = search_input(
            "browse.searchArtists",
            |this: &mut Self, query, cx| {
                this.query = query;
                this.refresh_shown(cx);
            },
            window,
            cx,
        );
        let subscriptions = vec![
            search_subscription,
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, AppEvent::TracksChanged | AppEvent::TracksRemoved(_)) {
                    this.reload(cx);
                }
            }),
        ];
        let mut this = Self {
            model,
            artists: Vec::new(),
            shown: Vec::new(),
            search,
            query: String::new(),
            loading: true,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |state, cx| state.focus(window, cx));
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let backend = self.model.read(cx).backend();
        run_bg(cx, backend, Backend::get_all_artists, |this, result, cx| {
            this.loading = false;
            match result {
                Ok(artists) => this.artists = artists,
                Err(err) => {
                    this.model.update(cx, |_, cx| {
                        AppModel::notify_critical("action.loadArtists", &err, cx);
                    });
                }
            }
            this.refresh_shown(cx);
        });
    }

    fn refresh_shown(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim();
        self.shown = self
            .artists
            .iter()
            .filter(|a| query.is_empty() || matches(&a.name, query))
            .cloned()
            .collect();
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|index| {
                let artist = self.shown.get(index)?;
                let name = artist.name.clone();
                let count = trp(
                    cx,
                    "common.trackCount",
                    &[("count", artist.track_count.to_string())],
                );
                Some(
                    h_flex()
                        .id(("artist", index))
                        .w_full()
                        .h(px(ARTIST_ROW_HEIGHT))
                        .gap_3()
                        .px_5()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::row_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let view = ActiveView::ArtistDetail {
                                artist: name.clone(),
                            };
                            this.model
                                .update(cx, |model, cx| model.set_active_view(view, cx));
                        }))
                        .child(
                            div()
                                .size(px(40.))
                                .flex_none()
                                .rounded_full()
                                .bg(theme::cover_placeholder())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::User)
                                        .size_5()
                                        .text_color(theme::text_muted()),
                                ),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .truncate()
                                        .child(artist.name.clone()),
                                )
                                .child(
                                    div().text_xs().text_color(theme::text_muted()).child(count),
                                ),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for ArtistList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(page_header(tr(cx, "sidebar.artists"), &self.search))
            .map(|this| {
                if self.loading {
                    this.child(centered_note(tr(cx, "common.loading")))
                } else if self.shown.is_empty() {
                    this.child(centered_note(tr(cx, "browse.noArtists")))
                } else {
                    this.child(
                        div()
                            .id("artist-rows")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                uniform_list(
                                    "artists",
                                    self.shown.len(),
                                    cx.processor(Self::render_rows),
                                )
                                .track_scroll(&self.scroll)
                                .size_full(),
                            )
                            .vertical_scrollbar(&self.scroll),
                    )
                }
            })
    }
}

// ── Albums ──────────────────────────────────────────────────────────────

pub struct AlbumList {
    model: Entity<AppModel>,
    albums: Vec<AlbumSummary>,
    search: Entity<InputState>,
    query: String,
    loading: bool,
    _subscriptions: Vec<Subscription>,
}

impl AlbumList {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (search, search_subscription) = search_input(
            "browse.searchAlbums",
            |this: &mut Self, query, cx| {
                this.query = query;
                cx.notify();
            },
            window,
            cx,
        );
        let subscriptions = vec![
            search_subscription,
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, AppEvent::TracksChanged | AppEvent::TracksRemoved(_)) {
                    this.reload(cx);
                }
            }),
        ];
        let mut this = Self {
            model,
            albums: Vec::new(),
            search,
            query: String::new(),
            loading: true,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |state, cx| state.focus(window, cx));
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let backend = self.model.read(cx).backend();
        run_bg(cx, backend, Backend::get_all_albums, |this, result, cx| {
            this.loading = false;
            match result {
                Ok(albums) => this.albums = albums,
                Err(err) => {
                    this.model.update(cx, |_, cx| {
                        AppModel::notify_critical("action.loadAlbums", &err, cx);
                    });
                }
            }
            cx.notify();
        });
    }

    fn render_card(index: usize, album: &AlbumSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let view = ActiveView::AlbumDetail {
            album: album.name.clone(),
            artist: album.artist.clone(),
        };
        let count = trp(
            cx,
            "common.trackCount",
            &[("count", album.track_count.to_string())],
        );
        v_flex()
            .id(("album", index))
            .w(px(160.))
            .gap_2()
            .p_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|style| style.bg(theme::row_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                let view = view.clone();
                this.model
                    .update(cx, |model, cx| model.set_active_view(view, cx));
            }))
            .child(
                div()
                    .size(px(144.))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(theme::cover_placeholder())
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|this| match &album.cover_art_path {
                        Some(path) => this.child(
                            img(PathBuf::from(path))
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .with_fallback(|| {
                                    icon(Lucide::Disc3)
                                        .size_12()
                                        .text_color(theme::text_faint())
                                        .into_any_element()
                                }),
                        ),
                        None => this.child(
                            icon(Lucide::Disc3)
                                .size_12()
                                .text_color(theme::text_faint()),
                        ),
                    }),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .truncate()
                            .child(album.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .truncate()
                            .child(album.artist.clone()),
                    )
                    .child(div().text_xs().text_color(theme::text_muted()).child(count)),
            )
    }
}

impl Render for AlbumList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query.trim().to_owned();
        let shown: Vec<AlbumSummary> = self
            .albums
            .iter()
            .filter(|a| query.is_empty() || matches(&a.name, &query) || matches(&a.artist, &query))
            .cloned()
            .collect();
        let cards: Vec<_> = shown
            .iter()
            .enumerate()
            .map(|(index, album)| Self::render_card(index, album, cx).into_any_element())
            .collect();
        v_flex()
            .size_full()
            .child(page_header(tr(cx, "sidebar.albums"), &self.search))
            .map(|this| {
                if self.loading {
                    this.child(centered_note(tr(cx, "common.loading")))
                } else if shown.is_empty() {
                    this.child(centered_note(tr(cx, "browse.noAlbums")))
                } else {
                    this.child(
                        div()
                            .id("album-grid")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_start()
                                    .gap_2()
                                    .px_4()
                                    .pb_4()
                                    .children(cards),
                            ),
                    )
                }
            })
    }
}
