//! The left column: navigation, the playlists, and the library actions.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};

use crate::app::{AppModel, Lang, tr, trp};
use crate::logic::reorder::Direction;
use crate::logic::reveal::ActiveView;
use crate::ui::track_page::DraggedTracks;
use crate::ui::{dialogs, icon, theme};

pub struct Sidebar {
    model: Entity<AppModel>,
    new_input: Option<Entity<InputState>>,
    rename: Option<(i64, Entity<InputState>)>,
    /// Keeps the open name field's events coming; dropped with the field.
    input_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&model, |_, _, cx| cx.notify())];
        Self {
            model,
            new_input: None,
            rename: None,
            input_subscription: None,
            _subscriptions: subscriptions,
        }
    }

    fn go_to(&self, view: ActiveView, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.set_active_view(view, cx));
    }

    // ── New playlist ────────────────────────────────────────────────────

    fn show_new_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit(cx);
        let placeholder = tr(cx, "sidebar.playlistNamePlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self.input_subscription =
            Some(
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.commit_new(cx);
                    }
                }),
            );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.new_input = Some(input);
        cx.notify();
    }

    fn commit_new(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.new_input.take() else {
            return;
        };
        let name = input.read(cx).value().to_string();
        self.model
            .update(cx, |model, cx| model.create_playlist(&name, cx));
        self.input_subscription = None;
        cx.notify();
    }

    // ── Rename ──────────────────────────────────────────────────────────

    fn start_rename(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.model.read(cx).playlist(id).map(|pl| pl.name.clone()) else {
            return;
        };
        self.cancel_edit(cx);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        self.input_subscription =
            Some(
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.commit_rename(cx);
                    }
                }),
            );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.rename = Some((id, input));
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some((id, input)) = self.rename.take() else {
            return;
        };
        let name = input.read(cx).value().to_string();
        self.model
            .update(cx, |model, cx| model.rename_playlist(id, &name, cx));
        self.input_subscription = None;
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.new_input = None;
        self.rename = None;
        self.input_subscription = None;
        cx.notify();
    }

    /// Escape in a name field. The field passes the action on when it has
    /// nothing of its own to dismiss.
    fn on_edit_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit(cx);
    }

    // ── Delete ──────────────────────────────────────────────────────────

    fn confirm_delete(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.model.read(cx).playlist(id).map(|pl| pl.name.clone()) else {
            return;
        };
        let model = self.model.clone();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let model = model.clone();
            alert
                .confirm()
                .title(tr(cx, "sidebar.deletePlaylist"))
                .description(trp(
                    cx,
                    "sidebar.deletePlaylistConfirm",
                    &[("name", name.clone())],
                ))
                .ok_text(tr(cx, "sidebar.delete"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr(cx, "common.cancel"))
                .on_ok(move |_, _, cx| {
                    model.update(cx, |model, cx| model.delete_playlist(id, cx));
                    true
                })
        });
    }

    // ── Folders ─────────────────────────────────────────────────────────

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let model = self.model.clone();
        cx.spawn(async move |_, cx| match picked.await {
            Ok(Ok(Some(paths))) => {
                if let Some(folder) = paths.into_iter().next() {
                    let folder = folder.to_string_lossy().into_owned();
                    model.update(cx, |model, cx| model.scan_folder(folder, cx));
                }
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(err)) => {
                model.update(cx, |_, cx| {
                    AppModel::notify_critical("action.scanFolder", &err, cx);
                });
            }
        })
        .detach();
    }

    // ── Rendering ───────────────────────────────────────────────────────

    fn nav_item(
        id: impl Into<gpui_kit::ElementId>,
        label: impl Into<SharedString>,
        glyph: impl Into<Icon>,
        active: bool,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        h_flex()
            .id(id)
            .w_full()
            .gap_2p5()
            .px_4()
            .py_2()
            .text_sm()
            .cursor_pointer()
            .map(|this| {
                if active {
                    this.bg(theme::accent_wash(0x26))
                        .text_color(theme::accent())
                } else {
                    this.text_color(theme::text_secondary())
                        .hover(|style| style.bg(theme::accent_wash(0x1a)).text_color(theme::text()))
                }
            })
            .child(Icon::new(glyph).size_4().flex_none())
            .child(div().flex_1().min_w_0().truncate().child(label.into()))
    }

    fn render_playlist(
        &self,
        id: i64,
        name: &str,
        active: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        let key = id as usize;
        if let Some((_, input)) = self.rename.as_ref().filter(|(editing, _)| *editing == id) {
            return div()
                .px_3()
                .py_1()
                .on_action(cx.listener(Self::on_edit_escape))
                .child(Input::new(input).small())
                .into_any_element();
        }

        let view = cx.entity();
        let model = self.model.clone();
        Self::nav_item(
            ("playlist", key),
            name.to_owned(),
            icon(Lucide::ListMusic),
            active,
        )
        .group("playlist-row")
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if event.click_count() >= 2 {
                this.start_rename(id, window, cx);
            } else {
                this.go_to(ActiveView::Playlist(id), cx);
            }
        }))
        .drag_over::<DraggedTracks>(|style, _, _, _| style.bg(theme::accent_wash(0x40)))
        .on_drop(cx.listener(move |this, dragged: &DraggedTracks, _, cx| {
            let ids = dragged.ids.to_vec();
            this.model
                .update(cx, |model, cx| model.add_to_playlist(id, ids, false, cx));
        }))
        .child(
            div()
                .flex_none()
                .invisible()
                .group_hover("playlist-row", gpui_kit::Styled::visible)
                .child(
                    Button::new(("delete-playlist", key))
                        .ghost()
                        .xsmall()
                        .icon(icon(Lucide::X))
                        .tooltip(tr(cx, "sidebar.deletePlaylist"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.confirm_delete(id, window, cx);
                        })),
                ),
        )
        .context_menu(move |menu, window, cx| {
            let (can_up, can_down) = {
                let model = model.read(cx);
                (
                    model.can_move_playlist(id, Direction::Up),
                    model.can_move_playlist(id, Direction::Down),
                )
            };
            let move_item = |label_key: &str, direction: Direction, enabled: bool| {
                let model = model.clone();
                PopupMenuItem::new(format!(
                    "{}   Ctrl+Shift+{}",
                    tr(cx, label_key),
                    match direction {
                        Direction::Up => "↑",
                        Direction::Down => "↓",
                    }
                ))
                .disabled(!enabled)
                .on_click(move |_, _, cx| {
                    model.update(cx, |model, cx| model.move_playlist(id, direction, cx));
                })
            };
            menu.item(move_item("common.moveUp", Direction::Up, can_up))
                .item(move_item("common.moveDown", Direction::Down, can_down))
                .separator()
                .item(
                    PopupMenuItem::new(tr(cx, "sidebar.rename")).on_click(window.listener_for(
                        &view,
                        move |this, _, window, cx| {
                            this.start_rename(id, window, cx);
                        },
                    )),
                )
                .item(
                    PopupMenuItem::new(tr(cx, "sidebar.delete"))
                        .danger()
                        .on_click(window.listener_for(&view, move |this, _, window, cx| {
                            this.confirm_delete(id, window, cx);
                        })),
                )
        })
        .into_any_element()
    }
}

impl Render for Sidebar {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let active = model.active_view().clone();
        let scanning = model.is_scanning();
        let playlists: Vec<(i64, String)> = model
            .playlists()
            .iter()
            .map(|pl| (pl.id, pl.name.clone()))
            .collect();
        let locale_name = cx.global::<Lang>().0.name();

        let nav = |id: &'static str, key: &str, glyph: Icon, is_active: bool, view: ActiveView| {
            Self::nav_item(id, tr(cx, key), glyph, is_active)
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(view.clone(), cx)))
        };
        let footer_button = |id: &'static str, label: String, glyph: Icon| {
            Button::new(id)
                .ghost()
                .small()
                .w_full()
                .icon(glyph)
                .label(label)
        };

        v_flex()
            .size_full()
            .py_4()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(
                h_flex()
                    .gap_2()
                    .px_4()
                    .pb_5()
                    .child(
                        Icon::default()
                            .path(crate::ui::LOGO_PATH)
                            .size_6()
                            .text_color(theme::accent()),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_bold()
                            .text_color(theme::accent())
                            .child("Lyra Music"),
                    ),
            )
            .child(nav(
                "nav-library",
                "sidebar.allMusic",
                icon(Lucide::Music),
                active == ActiveView::Library,
                ActiveView::Library,
            ))
            .child(nav(
                "nav-artists",
                "sidebar.artists",
                Icon::new(IconName::User),
                matches!(
                    active,
                    ActiveView::Artists | ActiveView::ArtistDetail { .. }
                ),
                ActiveView::Artists,
            ))
            .child(nav(
                "nav-albums",
                "sidebar.albums",
                icon(Lucide::Disc3),
                matches!(active, ActiveView::Albums | ActiveView::AlbumDetail { .. }),
                ActiveView::Albums,
            ))
            .child(nav(
                "nav-most-played",
                "sidebar.mostPlayed",
                Icon::new(IconName::Star),
                active == ActiveView::MostPlayed,
                ActiveView::MostPlayed,
            ))
            .child(
                h_flex()
                    .justify_between()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme::text_faint())
                    .child(tr(cx, "sidebar.playlists").to_uppercase())
                    .child(
                        Button::new("new-playlist")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip(tr(cx, "sidebar.newPlaylist"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_new_input(window, cx);
                            })),
                    ),
            )
            .when_some(self.new_input.clone(), |this, input| {
                this.child(
                    h_flex()
                        .gap_1()
                        .px_3()
                        .pb_2()
                        .on_action(cx.listener(Self::on_edit_escape))
                        .child(div().flex_1().min_w_0().child(Input::new(&input).small()))
                        .child(
                            Button::new("confirm-playlist")
                                .primary()
                                .small()
                                .label(tr(cx, "sidebar.confirm"))
                                .on_click(cx.listener(|this, _, _, cx| this.commit_new(cx))),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("playlists")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(playlists.iter().map(|(id, name)| {
                        self.render_playlist(*id, name, active == ActiveView::Playlist(*id), cx)
                    })),
            )
            .child(
                v_flex()
                    .gap_1()
                    .px_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(
                        footer_button(
                            "shortcuts",
                            tr(cx, "sidebar.shortcuts"),
                            icon(Lucide::Keyboard),
                        )
                        .on_click(|_, window, cx| dialogs::open_shortcuts(window, cx)),
                    )
                    .child(
                        footer_button("language", locale_name.to_owned(), icon(Lucide::Languages))
                            .tooltip(tr(cx, "language.switch"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model.update(cx, AppModel::toggle_locale);
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div().flex_1().child(
                                    footer_button(
                                        "scan-folder",
                                        tr(
                                            cx,
                                            if scanning {
                                                "folders.scanning"
                                            } else {
                                                "folders.scan"
                                            },
                                        ),
                                        icon(Lucide::FolderPlus),
                                    )
                                    .loading(scanning)
                                    .disabled(scanning)
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx))),
                                ),
                            )
                            .child({
                                let model = self.model.clone();
                                Button::new("manage-folders")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Settings)
                                    .tooltip(tr(cx, "folders.manage"))
                                    .on_click(move |_, window, cx| {
                                        dialogs::open_watched_folders(&model, window, cx);
                                    })
                            }),
                    ),
            )
    }
}
