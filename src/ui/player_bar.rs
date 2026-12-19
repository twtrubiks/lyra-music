//! The bar along the bottom: what is playing, transport controls, progress,
//! volume. In mini mode it is the whole window.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId, Entity,
    EventEmitter, Font, FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ObjectFit, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, TextRun, Window, div, font, img, px,
};

use crate::app::{AppEvent, AppModel, tr};
use crate::logic::format::format_duration;
use crate::logic::keyboard::seek_key_target;
use crate::logic::lrc::ParsedLyrics;
use crate::logic::marquee::{marquee_duration_secs, text_overflows};
use crate::logic::playmode::RepeatMode;
use crate::models::track::Track;
use crate::ui::{icon, theme};

/// Room for the now-playing text: the 220 px block less the cover and the gap.
const TEXT_BOX_WIDTH: Pixels = px(152.);

pub enum PlayerBarEvent {
    /// Show the playing track in the track list.
    Reveal,
}

pub struct PlayerBar {
    model: Entity<AppModel>,
    progress: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// The position under the thumb while the user drags the progress bar.
    seeking: Option<f32>,
    volume_dragging: bool,
    progress_max: f32,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PlayerBarEvent> for PlayerBar {}

impl PlayerBar {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let progress = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.5));
        let initial_volume = model.read(cx).volume();
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.02)
                .default_value(initial_volume)
        });
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if matches!(event, AppEvent::Progress) {
                    this.sync_sliders(window, cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&progress, |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    this.seeking = Some(value.start());
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    this.seeking = None;
                    let secs = f64::from(value.start());
                    this.model.update(cx, |model, cx| model.seek(secs, cx));
                }
            }),
            cx.subscribe(&volume, |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    this.volume_dragging = true;
                    let volume = value.start();
                    this.model
                        .update(cx, |model, cx| model.set_volume(volume, cx));
                }
                SliderEvent::Release(_) => this.volume_dragging = false,
            }),
        ];
        let mut this = Self {
            model,
            progress,
            volume,
            seeking: None,
            volume_dragging: false,
            progress_max: 1.,
            _subscriptions: subscriptions,
        };
        this.sync_sliders(window, cx);
        this
    }

    /// Move the slider thumbs to where the player is, unless the user is
    /// holding one.
    #[allow(clippy::cast_possible_truncation)]
    fn sync_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let position = model.position_secs() as f32;
        let duration = model.duration_secs() as f32;
        let volume = model.volume();
        let max = if duration > 0. { duration } else { 1. };
        let max_changed = (max - self.progress_max).abs() > f32::EPSILON;
        self.progress_max = max;
        let seeking = self.seeking.is_some();
        self.progress.update(cx, |state, cx| {
            if max_changed {
                state.set_max(max, window, cx);
            }
            if !seeking {
                state.set_value(position, window, cx);
            }
        });
        if !self.volume_dragging {
            self.volume
                .update(cx, |state, cx| state.set_value(volume, window, cx));
        }
    }

    /// Keys on the focused progress bar seek by 5 s (arrows) or 30 s (Page
    /// Up/Down), or to either end, ahead of the slider's own small steps.
    fn on_progress_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        let model = self.model.read(cx);
        let Some(target) =
            seek_key_target(&keystroke.key, model.position_secs(), model.duration_secs())
        else {
            return;
        };
        self.model.update(cx, |model, cx| model.seek(target, cx));
        cx.stop_propagation();
    }

    fn mode_button(id: &'static str, glyph: Lucide, active: bool, tooltip: String) -> Button {
        let glyph = icon(glyph).text_color(if active {
            theme::accent()
        } else {
            theme::text_muted()
        });
        Button::new(id).ghost().icon(glyph).tooltip(tooltip)
    }

    /// One line of the now-playing text. It scrolls in a loop when it is
    /// wider than its box, and otherwise just sits there.
    fn marquee(
        id: &'static str,
        text: &str,
        size: Pixels,
        weight: FontWeight,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        // Shaping takes a single line.
        let text: SharedString = text.replace(['\n', '\r'], " ").into();
        let run = TextRun {
            len: text.len(),
            font: Font {
                weight,
                ..font(cx.theme().font_family.clone())
            },
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = window
            .text_system()
            .shape_line(text.clone(), size, &[run], None)
            .width;
        let line = div().text_size(size).font_weight(weight);
        if !text_overflows(width.into(), TEXT_BOX_WIDTH.into()) {
            return line.truncate().child(text).into_any_element();
        }
        // Two copies a gap apart, moved left by one copy and one gap per
        // loop: the second copy ends exactly where the first began.
        let gap = size * 3.;
        let travel = width + gap;
        let duration = Duration::from_secs_f32(marquee_duration_secs(width.into()));
        line.flex()
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .gap(gap)
                    .whitespace_nowrap()
                    .child(div().flex_none().child(text.clone()))
                    .child(div().flex_none().child(text.clone()))
                    .with_animation(
                        ElementId::Name(format!("{id}-{text}").into()),
                        Animation::new(duration).repeat(),
                        move |this, delta| this.ml(-travel * delta),
                    ),
            )
            .into_any_element()
    }

    fn render_track_info(
        track: Option<&Track>,
        mini: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let can_reveal = track.is_some() && !mini;
        let cover = div()
            .size(px(56.))
            .flex_none()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(theme::cover_placeholder())
            .flex()
            .items_center()
            .justify_center()
            .map(|this| match track.and_then(|t| t.cover_art_path.as_ref()) {
                Some(path) => this.child(
                    img(PathBuf::from(path))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
                None => this.child(icon(Lucide::Music).size_6().text_color(theme::text_faint())),
            });
        let (title, artist) = match track {
            Some(track) => (track.title.clone(), track.artist.clone()),
            None => (tr(cx, "player.noTrack"), String::new()),
        };
        let reveal_hint = tr(cx, "player.revealPlaying");
        h_flex()
            .id("track-info")
            .w(px(220.))
            .flex_none()
            .gap_3()
            .when(can_reveal, |this| {
                this.cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(reveal_hint.clone()).build(window, cx))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PlayerBarEvent::Reveal)))
            })
            .child(cover)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Self::marquee(
                        "title",
                        &title,
                        px(14.),
                        FontWeight::SEMIBOLD,
                        window,
                        cx,
                    ))
                    .child(div().text_color(theme::text_muted()).child(Self::marquee(
                        "artist",
                        &artist,
                        px(12.),
                        FontWeight::NORMAL,
                        window,
                        cx,
                    ))),
            )
    }
}

impl Render for PlayerBar {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let mini = model.mini_mode();
        let track = model.current_track().cloned();
        let is_playing = model.is_playing();
        let shuffle = model.shuffle();
        let repeat = model.repeat();
        let can_next = model.can_next();
        let can_prev = model.can_prev();
        let volume = model.volume();
        let show_lyrics = model.show_lyrics();
        let duration = model.duration_secs();
        let position = self.seeking.map_or(model.position_secs(), f64::from);
        let lyrics_kind = model.lyrics().lyrics.as_ref().map(ParsedLyrics::is_synced);

        let repeat_title = tr(
            cx,
            match repeat {
                RepeatMode::Off => "player.repeatOff",
                RepeatMode::All => "player.repeatAll",
                RepeatMode::One => "player.repeatOne",
            },
        );
        let lyrics_title = tr(
            cx,
            match lyrics_kind {
                Some(true) => "player.lyricsSynced",
                Some(false) => "player.lyricsPlain",
                None => "player.lyrics",
            },
        );
        let model_entity = self.model.clone();
        let act = move |f: fn(&mut AppModel, &mut Context<AppModel>)| {
            let model = model_entity.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                model.update(cx, f);
            }
        };

        let controls = h_flex()
            .flex_none()
            .gap_1()
            .when(!mini, |this| {
                this.child(
                    Self::mode_button(
                        "shuffle",
                        Lucide::Shuffle,
                        shuffle,
                        tr(cx, "player.shuffle"),
                    )
                    .on_click(act(AppModel::toggle_shuffle)),
                )
            })
            .child(
                Button::new("previous")
                    .ghost()
                    .icon(icon(Lucide::SkipBack))
                    .tooltip(tr(cx, "player.previous"))
                    .disabled(!can_prev)
                    .on_click(act(AppModel::prev)),
            )
            .child(
                Button::new("play-pause")
                    .primary()
                    .large()
                    .icon(if is_playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .tooltip(tr(
                        cx,
                        if is_playing {
                            "player.pause"
                        } else {
                            "player.play"
                        },
                    ))
                    .disabled(track.is_none())
                    .on_click(act(AppModel::toggle_play_pause)),
            )
            .child(
                Button::new("next")
                    .ghost()
                    .icon(icon(Lucide::SkipForward))
                    .tooltip(tr(cx, "player.next"))
                    .disabled(!can_next)
                    .on_click(act(AppModel::next)),
            )
            .when(!mini, |this| {
                let glyph = if repeat == RepeatMode::One {
                    Lucide::Repeat1
                } else {
                    Lucide::Repeat
                };
                this.child(
                    Self::mode_button("repeat", glyph, repeat != RepeatMode::Off, repeat_title)
                        .on_click(act(AppModel::cycle_repeat)),
                )
            });

        let time = |secs: f64| {
            div()
                .w(px(44.))
                .flex_none()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format_duration(secs))
        };
        let volume_glyph = if volume <= 0. {
            Lucide::VolumeX
        } else if volume < 0.5 {
            Lucide::Volume1
        } else {
            Lucide::Volume2
        };

        h_flex()
            .size_full()
            .gap_4()
            .px_5()
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .child(Self::render_track_info(track.as_ref(), mini, window, cx))
            .child(controls)
            .when(mini, |this| this.child(div().flex_1()))
            .when(!mini, |this| {
                this.child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(time(position).text_right())
                        .child(
                            div()
                                .flex_1()
                                .capture_key_down(cx.listener(Self::on_progress_key))
                                .child(
                                    Slider::new(&self.progress)
                                        .horizontal()
                                        .disabled(track.is_none())
                                        .accessibility_label(tr(cx, "player.seek")),
                                ),
                        )
                        .child(time(duration)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(icon(volume_glyph).size_4().text_color(theme::text_muted()))
                        .child(
                            div().w(px(90.)).child(
                                Slider::new(&self.volume)
                                    .horizontal()
                                    .accessibility_label(tr(cx, "player.volume")),
                            ),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            Self::mode_button(
                                "lyrics",
                                Lucide::MicVocal,
                                show_lyrics,
                                lyrics_title,
                            )
                            .on_click(act(AppModel::toggle_lyrics)),
                        )
                        .when_some(lyrics_kind, |this, synced| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(4.))
                                    .right(px(4.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(if synced {
                                        theme::accent()
                                    } else {
                                        theme::text_muted()
                                    }),
                            )
                        }),
                )
            })
            .child(
                Button::new("mini")
                    .ghost()
                    .icon(if mini {
                        icon(Lucide::Maximize).text_color(theme::accent())
                    } else {
                        icon(Lucide::PictureInPicture2).text_color(theme::text_muted())
                    })
                    .tooltip(tr(cx, "player.miniPlayer"))
                    .on_click(act(AppModel::toggle_mini_mode)),
            )
    }
}
