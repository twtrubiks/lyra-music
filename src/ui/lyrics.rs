//! The lyrics panel, laid over the main area. Synced lyrics follow playback
//! and keep the current line centred.

use std::time::{Duration, Instant};

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};

use crate::app::{AppEvent, AppModel, OnlineStatus, tr};
use crate::logic::glide::glide_progress;
use crate::logic::lrc::{ParsedLyrics, current_line_index};
use crate::ui::theme;

/// How long auto-scroll stays off after the user scrolls.
const USER_SCROLL_PAUSE: Duration = Duration::from_secs(3);
/// A position jump larger than this is a seek, which resumes auto-scroll.
const SEEK_JUMP_SECS: f64 = 2.0;
/// Children of the scroll area before the first lyric line.
const LEADING_CHILDREN: usize = 1;

struct Glide {
    from: Pixels,
    to: Pixels,
    started: Instant,
}

pub struct LyricsPanel {
    model: Entity<AppModel>,
    scroll: ScrollHandle,
    active: Option<usize>,
    /// The line to bring to the centre once it has been laid out.
    centre_pending: bool,
    user_scrolled_at: Option<Instant>,
    /// The move towards the centred position that is under way.
    glide: Option<Glide>,
    last_position: f64,
    _subscriptions: Vec<Subscription>,
}

impl LyricsPanel {
    pub fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&model, |this, _, cx| {
                this.centre_pending = true;
                cx.notify();
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, AppEvent::Progress) {
                    this.on_progress(cx);
                }
            }),
        ];
        Self {
            model,
            scroll: ScrollHandle::new(),
            active: None,
            centre_pending: true,
            user_scrolled_at: None,
            glide: None,
            last_position: 0.,
            _subscriptions: subscriptions,
        }
    }

    fn on_progress(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if !model.show_lyrics() {
            return;
        }
        let position = model.position_secs();
        let active = match &model.lyrics().lyrics {
            Some(ParsedLyrics::Synced(lines)) => current_line_index(lines, position),
            _ => None,
        };
        if (position - self.last_position).abs() > SEEK_JUMP_SECS {
            self.user_scrolled_at = None;
            self.centre_pending = true;
        }
        self.last_position = position;
        // The pause after a manual scroll is over: go back to the active line.
        if self.user_scrolled_at.is_some() && !self.auto_scroll_paused() {
            self.user_scrolled_at = None;
            self.centre_pending = true;
        }
        if active != self.active {
            self.active = active;
            self.centre_pending = true;
            cx.notify();
        }
        if self.centre_active_line() {
            cx.notify();
        }
    }

    fn auto_scroll_paused(&self) -> bool {
        self.user_scrolled_at
            .is_some_and(|at| at.elapsed() < USER_SCROLL_PAUSE)
    }

    /// Start moving the active line to the middle of the panel; whether a
    /// move began. Uses the layout of the last paint, so it runs on the tick
    /// after the line changed.
    fn centre_active_line(&mut self) -> bool {
        if !self.centre_pending || self.auto_scroll_paused() {
            return false;
        }
        let Some(index) = self.active else {
            return false;
        };
        let Some(line) = self.scroll.bounds_for_item(index + LEADING_CHILDREN) else {
            return false;
        };
        let viewport = self.scroll.bounds();
        let from = self.scroll.offset().y;
        // The line's bounds are where it is laid out, before any scrolling.
        let to = (viewport.center().y - line.center().y).clamp(-self.scroll.max_offset().y, px(0.));
        self.centre_pending = false;
        if (to - from).abs() < px(1.) {
            return false;
        }
        self.glide = Some(Glide {
            from,
            to,
            started: Instant::now(),
        });
        true
    }

    /// Move the panel along the glide under way, one frame at a time.
    fn step_glide(&mut self, window: &mut Window) {
        let Some(glide) = &self.glide else {
            return;
        };
        let progress = glide_progress(glide.started.elapsed().as_secs_f32());
        let mut offset = self.scroll.offset();
        offset.y = glide.from + (glide.to - glide.from) * progress;
        self.scroll.set_offset(offset);
        if progress < 1. {
            window.request_animation_frame();
        } else {
            self.glide = None;
        }
    }

    fn pause_auto_scroll(&mut self) {
        self.user_scrolled_at = Some(Instant::now());
        self.glide = None;
    }

    /// An online search needs a real artist name.
    fn searchable_online(&self, cx: &App) -> bool {
        self.model.read(cx).current_track().is_some_and(|t| {
            let artist = t.artist.trim();
            !artist.is_empty() && artist != "Unknown Artist"
        })
    }

    /// What sits above unsynced lyrics: the offer to look for synced ones,
    /// when the track can be searched for.
    fn render_plain_top(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        if self.searchable_online(cx) {
            div().pt_10().pb_7().child(self.render_online_search(
                "lyrics.searchSynced",
                "lyrics.onlineSyncedNotFound",
                cx,
            ))
        } else {
            div().h(px(40.)).flex_none()
        }
    }

    fn render_online_search(
        &self,
        button_key: &str,
        not_found_key: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let model = self.model.read(cx);
        let status = model.lyrics().online;
        let searchable = self.searchable_online(cx);
        let hint = |text: String| div().text_sm().text_color(theme::text_faint()).child(text);
        v_flex().items_center().gap_2p5().map(|this| {
            if !searchable {
                return this.child(hint(tr(cx, "lyrics.missingArtist")));
            }
            if status == OnlineStatus::Searching {
                return this.child(hint(tr(cx, "lyrics.searching")));
            }
            this.child(
                Button::new("search-lyrics")
                    .outline()
                    .small()
                    .label(tr(cx, button_key))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, AppModel::search_lyrics_online);
                    })),
            )
            .when(status == OnlineStatus::NotFound, |this| {
                this.child(hint(tr(cx, not_found_key)))
            })
            .when(status == OnlineStatus::Error, |this| {
                this.child(hint(tr(cx, "lyrics.onlineError")))
            })
        })
    }
}

impl Render for LyricsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step_glide(window);
        let model = self.model.read(cx);
        let has_track = model.current_track().is_some();
        let loading = model.lyrics().loading;
        let note = |text: String| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::text_muted())
                .child(text)
        };
        if !has_track {
            return note(tr(cx, "lyrics.noTrack")).into_any_element();
        }
        if loading {
            return note(tr(cx, "lyrics.loading")).into_any_element();
        }
        // Padding of about half the panel lets the first and last line reach
        // the centre.
        let padding = window.viewport_size().height * 0.3;
        let lines = v_flex()
            .id("lyrics")
            .size_full()
            .items_center()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .on_scroll(cx.listener(|this, _, _, _| this.pause_auto_scroll()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.pause_auto_scroll()),
            );
        let line = || div().w_full().max_w(px(640.)).px_6().py_1p5().text_center();

        match &self.model.read(cx).lyrics().lyrics {
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3p5()
                .text_color(theme::text_muted())
                .child(tr(cx, "lyrics.notFound"))
                .child(self.render_online_search(
                    "lyrics.searchOnline",
                    "lyrics.onlineNotFound",
                    cx,
                ))
                .into_any_element(),
            Some(ParsedLyrics::Synced(synced)) => {
                let active = self.active;
                let rows: Vec<_> = synced
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let text = if entry.text.is_empty() {
                            "♪".to_owned()
                        } else {
                            entry.text.clone()
                        };
                        if active == Some(index) {
                            line()
                                .text_size(px(22.))
                                .font_bold()
                                .text_color(gpui_kit::white())
                                .child(text)
                        } else {
                            line()
                                .text_size(px(18.))
                                .text_color(theme::text_muted())
                                .child(text)
                        }
                    })
                    .collect();
                lines
                    .child(div().h(padding).flex_none())
                    .children(rows)
                    .child(div().h(padding).flex_none())
                    .into_any_element()
            }
            Some(ParsedLyrics::Plain(plain)) => {
                let rows: Vec<_> = plain
                    .iter()
                    .map(|text| {
                        line()
                            .text_size(px(18.))
                            .text_color(gpui_kit::rgb(0x00cc_cccc))
                            .child(text.clone())
                    })
                    .collect();
                let top = self.render_plain_top(cx);
                lines
                    .child(top)
                    .children(rows)
                    .child(div().h(px(80.)).flex_none())
                    .into_any_element()
            }
        }
    }
}
