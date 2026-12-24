//! The dialogs: keyboard shortcuts, watched folders, track properties.

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Escape, Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};

use crate::app::{AppModel, tr};
use crate::backend::Backend;
use crate::logic::format::{format_duration, format_file_size, format_sample_rate};
use crate::models::track::TrackDetails;
use crate::models::watched_folder::WatchedFolder;
use crate::ui::{icon, pick_folder, run_bg, theme};
use gpui_kit::assets::IconName as Lucide;

// ── Keyboard shortcuts ──────────────────────────────────────────────────

type Shortcut = (&'static [&'static str], &'static str);

const SHORTCUTS: [(&str, &[Shortcut]); 3] = [
    (
        "shortcuts.categoryGlobal",
        &[
            (&["Space"], "shortcuts.playPause"),
            (&["←"], "shortcuts.seekBack"),
            (&["→"], "shortcuts.seekForward"),
            (&["↑"], "shortcuts.volumeUp"),
            (&["↓"], "shortcuts.volumeDown"),
            (&["N"], "shortcuts.next"),
            (&["P"], "shortcuts.previous"),
            (&["S"], "shortcuts.shuffle"),
            (&["R"], "shortcuts.repeat"),
            (&["M"], "shortcuts.miniMode"),
            (&["L"], "shortcuts.lyrics"),
            (&["Escape"], "shortcuts.dismiss"),
            (&["Ctrl", "F"], "shortcuts.search"),
            (&["Ctrl", "J"], "shortcuts.revealPlaying"),
            (&["?"], "shortcuts.showHelp"),
        ],
    ),
    (
        "shortcuts.categoryTrackList",
        &[
            (&["↑"], "shortcuts.focusUp"),
            (&["↓"], "shortcuts.focusDown"),
            (&["Shift", "↑"], "shortcuts.extendUp"),
            (&["Shift", "↓"], "shortcuts.extendDown"),
            (&["Ctrl", "A"], "shortcuts.selectAll"),
            (&["Enter"], "shortcuts.playFocused"),
            (&["Home"], "shortcuts.jumpFirst"),
            (&["End"], "shortcuts.jumpLast"),
            (&["Ctrl", "Shift", "↑"], "shortcuts.moveTracksUp"),
            (&["Ctrl", "Shift", "↓"], "shortcuts.moveTracksDown"),
            (&["Delete"], "shortcuts.removeTracks"),
            (&["Shift", "Delete"], "shortcuts.trashTracks"),
        ],
    ),
    (
        "shortcuts.categoryPlaylists",
        &[
            (&["Ctrl", "Shift", "↑"], "shortcuts.movePlaylistUp"),
            (&["Ctrl", "Shift", "↓"], "shortcuts.movePlaylistDown"),
        ],
    ),
];

fn key_cap(key: &str) -> impl IntoElement {
    div()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::panel())
        .text_xs()
        .text_color(theme::text())
        .child(key.to_owned())
}

/// The shortcuts dialog, while it is open.
#[derive(Default)]
struct ShortcutsDialog(Option<DialogId>);

impl Global for ShortcutsDialog {}

/// Whether the keyboard shortcuts are showing. While they are, `?` is the
/// only shortcut that does anything.
pub fn shortcuts_showing(window: &mut Window, cx: &mut App) -> bool {
    window.has_active_dialog(cx) && cx.default_global::<ShortcutsDialog>().0.is_some()
}

/// Show the keyboard shortcuts, or close them if they are showing.
pub fn open_shortcuts(window: &mut Window, cx: &mut App) {
    if let Some(id) = cx.default_global::<ShortcutsDialog>().0.take()
        && window.has_active_dialog(cx)
    {
        window.close_dialog_by_id(id, cx);
        return;
    }
    let id = window.open_dialog(cx, |dialog, _, cx| {
        let sections = SHORTCUTS.iter().map(|(title, shortcuts)| {
            v_flex()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme::accent())
                        .child(tr(cx, title).to_uppercase()),
                )
                .children(shortcuts.iter().map(|(keys, description)| {
                    h_flex()
                        .justify_between()
                        .gap_4()
                        .text_sm()
                        .child(
                            div()
                                .text_color(theme::text_secondary())
                                .child(tr(cx, description)),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .children(keys.iter().map(|key| key_cap(key))),
                        )
                }))
        });
        dialog
            .title(tr(cx, "shortcuts.title"))
            .w(px(480.))
            .on_close(|_, _, cx| cx.default_global::<ShortcutsDialog>().0 = None)
            .child(
                v_flex()
                    .id("shortcuts")
                    .max_h(px(460.))
                    .overflow_y_scroll()
                    .gap_5()
                    .pt_2()
                    .pr_2()
                    .children(sections),
            )
    });
    cx.default_global::<ShortcutsDialog>().0 = Some(id);
}

// ── Watched folders ─────────────────────────────────────────────────────

struct WatchedFolders {
    model: Entity<AppModel>,
    folders: Vec<WatchedFolder>,
    loading: bool,
    removing: Option<String>,
    /// Whether a scan was running when the model last changed: the list is
    /// loaded again when one ends, since it may have added a folder.
    scanning: bool,
    _subscription: Subscription,
}

impl WatchedFolders {
    fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&model, |this, model, cx| {
            let scanning = model.read(cx).is_scanning();
            let finished = this.scanning && !scanning;
            if this.scanning != scanning {
                this.scanning = scanning;
                cx.notify();
            }
            if finished {
                this.load(cx);
            }
        });
        let mut this = Self {
            scanning: model.read(cx).is_scanning(),
            model,
            folders: Vec::new(),
            loading: true,
            removing: None,
            _subscription: subscription,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let backend = self.model.read(cx).backend();
        run_bg(
            cx,
            backend,
            Backend::get_watched_folders,
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(folders) => this.folders = folders,
                    Err(err) => {
                        this.model.update(cx, |_, cx| {
                            AppModel::notify_critical("action.loadWatchedFolders", &err, cx);
                        });
                    }
                }
                cx.notify();
            },
        );
    }

    fn remove(&mut self, path: String, cx: &mut Context<Self>) {
        self.removing = Some(path.clone());
        cx.notify();
        let backend = self.model.read(cx).backend();
        let target = path.clone();
        run_bg(
            cx,
            backend,
            move |backend| backend.stop_watching(&target),
            move |this, result, cx| {
                this.removing = None;
                match result {
                    Ok(()) => this.folders.retain(|f| f.path != path),
                    Err(err) => {
                        this.model.update(cx, |_, cx| {
                            AppModel::notify_critical("action.stopWatching", &err, cx);
                        });
                    }
                }
                cx.notify();
            },
        );
    }
}

impl Render for WatchedFolders {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = |text: String| div().text_sm().text_color(theme::text_muted()).child(text);
        v_flex()
            .gap_3()
            .map(|this| {
                if self.loading {
                    return this.child(hint(tr(cx, "common.loading")));
                }
                if self.folders.is_empty() {
                    return this.child(hint(tr(cx, "folders.empty")));
                }
                this.child(
                    v_flex()
                        .id("watched-folders")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .gap_1()
                        .children(self.folders.iter().enumerate().map(|(index, folder)| {
                            let path = folder.path.clone();
                            let removing = self.removing.as_ref() == Some(&folder.path);
                            h_flex()
                                .gap_2()
                                .py_1()
                                .when(!folder.exists, |this| {
                                    let missing = tr(cx, "folders.missing");
                                    this.child(
                                        div()
                                            .id(("folder-missing", index))
                                            .tooltip(move |window, cx| {
                                                Tooltip::new(missing.clone()).build(window, cx)
                                            })
                                            .child(
                                                gpui_kit::component::Icon::new(
                                                    IconName::TriangleAlert,
                                                )
                                                .small()
                                                .text_color(theme::danger()),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id(("folder-path", index))
                                        .tooltip({
                                            let path = folder.path.clone();
                                            move |window, cx| {
                                                Tooltip::new(path.clone()).build(window, cx)
                                            }
                                        })
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .truncate()
                                        .when(!folder.exists, |this| {
                                            this.text_color(theme::text_muted()).line_through()
                                        })
                                        .child(folder.path.clone()),
                                )
                                .child(
                                    Button::new(("stop-watching", index))
                                        .outline()
                                        .xsmall()
                                        .label(tr(cx, "common.remove"))
                                        .disabled(removing)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove(path.clone(), cx);
                                        })),
                                )
                        })),
                )
            })
            .when(!self.loading, |this| {
                let model = self.model.clone();
                this.child(
                    h_flex().child(
                        Button::new("add-folder")
                            .outline()
                            .small()
                            .icon(icon(Lucide::FolderPlus))
                            .label(tr(
                                cx,
                                if self.scanning {
                                    "folders.scanning"
                                } else {
                                    "folders.add"
                                },
                            ))
                            .loading(self.scanning)
                            .disabled(self.scanning)
                            .on_click(move |_, _, cx| pick_folder(model.clone(), cx)),
                    ),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(tr(cx, "folders.note")),
            )
    }
}

pub fn open_watched_folders(model: &Entity<AppModel>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| WatchedFolders::new(model.clone(), cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(tr(cx, "folders.title"))
            .w(px(520.))
            .child(view.clone())
    });
}

// ── Track properties ────────────────────────────────────────────────────

struct TrackProperties {
    model: Entity<AppModel>,
    details: TrackDetails,
    editable: bool,
    /// Title, artist, album fields while editing.
    editing: Option<[Entity<InputState>; 3]>,
    saving: bool,
}

impl TrackProperties {
    fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |value: &str| {
            let value = value.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        self.editing = Some([
            field(&self.details.title),
            field(&self.details.artist),
            field(&self.details.album),
        ]);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &self.editing else {
            return;
        };
        if self.saving {
            return;
        }
        let [title, artist, album] = fields.each_ref().map(|f| f.read(cx).value().to_string());
        self.saving = true;
        cx.notify();
        let id = self.details.id;
        let backend = self.model.read(cx).backend();
        let sent = (title.clone(), artist.clone(), album.clone());
        run_bg(
            cx,
            backend,
            move |backend| backend.update_track_metadata(id, &sent.0, &sent.1, &sent.2),
            move |this, result, cx| {
                this.saving = false;
                match result {
                    Ok(updated) => {
                        this.details.title = title;
                        this.details.artist = artist;
                        this.details.album = album;
                        this.editing = None;
                        this.model
                            .update(cx, |model, cx| model.apply_updated_track(updated, cx));
                    }
                    Err(err) => {
                        this.model.update(cx, |_, cx| {
                            AppModel::notify_critical("action.updateMetadata", &err, cx);
                        });
                    }
                }
                cx.notify();
            },
        );
    }
}

impl Render for TrackProperties {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let details = &self.details;
        let row = |key: &str, value: gpui_kit::AnyElement| {
            h_flex()
                .items_start()
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(tr(cx, key)),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let text = |value: String| div().child(value).into_any_element();
        let field = |index: usize, value: &str| match &self.editing {
            Some(fields) => Input::new(&fields[index]).small().into_any_element(),
            None => text(value.to_owned()),
        };
        let divider = || div().h(px(1.)).bg(theme::border());
        let channels = details.channels.map(|count| match count {
            1 => tr(cx, "properties.mono"),
            2 => tr(cx, "properties.stereo"),
            other => format!("{other} ch"),
        });
        let format = if details.format.is_empty() {
            "—".to_owned()
        } else {
            details.format.clone()
        };

        v_flex()
            .gap_3()
            // Escape in a field cancels the edit; only the next one closes the dialog.
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.editing.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .child(
                v_flex()
                    .gap_2()
                    .child(row("properties.trackTitle", field(0, &details.title)))
                    .child(row("properties.artist", field(1, &details.artist)))
                    .child(row("properties.album", field(2, &details.album)))
                    .child(row(
                        "properties.duration",
                        text(format_duration(details.duration_secs)),
                    )),
            )
            .child(divider())
            .child(
                v_flex()
                    .gap_2()
                    .child(row("properties.format", text(format)))
                    .when_some(details.bitrate_kbps, |this, kbps| {
                        this.child(row("properties.bitrate", text(format!("{kbps} kbps"))))
                    })
                    .when_some(details.sample_rate_hz, |this, hz| {
                        this.child(row("properties.sampleRate", text(format_sample_rate(hz))))
                    })
                    .when_some(channels, |this, channels| {
                        this.child(row("properties.channels", text(channels)))
                    })
                    .when_some(details.bits_per_sample, |this, bits| {
                        this.child(row("properties.bitDepth", text(format!("{bits} bit"))))
                    }),
            )
            .child(divider())
            .child(
                v_flex()
                    .gap_2()
                    .child(row(
                        "properties.fileSize",
                        text(format_file_size(details.file_size_bytes)),
                    ))
                    .child(row(
                        "properties.filePath",
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(details.file_path.clone())
                            .into_any_element(),
                    )),
            )
            .when(self.editable, |this| {
                let saving = self.saving;
                this.child(h_flex().justify_end().gap_2().pt_1().map(|actions| {
                    if self.editing.is_some() {
                        actions
                            .child(
                                Button::new("cancel-edit")
                                    .outline()
                                    .small()
                                    .label(tr(cx, "common.cancel"))
                                    .disabled(saving)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("save-edit")
                                    .primary()
                                    .small()
                                    .label(tr(
                                        cx,
                                        if saving {
                                            "common.saving"
                                        } else {
                                            "common.save"
                                        },
                                    ))
                                    .loading(saving)
                                    .disabled(saving)
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            )
                    } else {
                        actions.child(
                            Button::new("edit")
                                .outline()
                                .small()
                                .icon(icon(gpui_kit::assets::IconName::Pencil))
                                .label(tr(cx, "common.edit"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_editing(window, cx);
                                })),
                        )
                    }
                }))
            })
    }
}

/// Read a track's details and show them. `editable` allows rewriting the
/// title, artist and album tags.
pub fn open_properties(
    model: &Entity<AppModel>,
    track_id: i64,
    editable: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let backend = model.read(cx).backend();
    let load = cx.background_spawn(async move { backend.get_track_details(track_id) });
    let model = model.clone();
    window
        .spawn(cx, async move |cx| {
            let result = load.await;
            cx.update(|window, cx| match result {
                Ok(details) => {
                    let view = cx.new(|_| TrackProperties {
                        model,
                        details,
                        editable,
                        editing: None,
                        saving: false,
                    });
                    window.open_dialog(cx, move |dialog, _, cx| {
                        dialog
                            .title(tr(cx, "properties.title"))
                            .w(px(480.))
                            .child(view.clone())
                    });
                }
                Err(err) => {
                    model.update(cx, |_, cx| {
                        AppModel::notify_critical("action.getTrackDetails", &err, cx);
                    });
                }
            })
            .ok();
        })
        .detach();
}
