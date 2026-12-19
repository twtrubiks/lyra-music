//! Lyra Music: entry point. Starts the backend, the tray and the window, and
//! routes backend events to the app state.

use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Global, QuitMode, TitlebarOptions,
    WindowBounds, WindowOptions,
};

use lyra_music_lib::app::{AppModel, Lang};
use lyra_music_lib::backend::Backend;
use lyra_music_lib::events::{BackendEvent, EventSink};
use lyra_music_lib::ui::{self, AppAssets, MainView};
use lyra_music_lib::{logging, paths, settings};

/// What outlives the window.
struct Shell {
    model: Entity<AppModel>,
    backend: Arc<Backend>,
    window: Option<AnyWindowHandle>,
    /// A window is being opened; a second request must not open another.
    opening: bool,
    /// Without a tray icon there is no way back to a closed window, so
    /// closing the window quits.
    has_tray: bool,
}

impl Global for Shell {}

fn quit(cx: &mut App) {
    let model = cx.global::<Shell>().model.clone();
    model.update(cx, |model, _| model.flush_settings());
    cx.global::<Shell>().backend.shutdown();
    cx.quit();
}

fn open_window(cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    if shell.opening || shell.window.is_some() {
        return;
    }
    shell.opening = true;
    let model = shell.model.clone();
    let last_bounds = cx.default_global::<ui::LastBounds>().0;
    let options = WindowOptions {
        window_bounds: Some(last_bounds.unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::centered(None, ui::WINDOW_SIZE, cx))
        })),
        window_min_size: Some(ui::WINDOW_MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Lyra Music".into()),
            ..Default::default()
        }),
        focus: true,
        app_id: Some("lyra-music".into()),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainView::new(model, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        cx.update(|cx| {
            let shell = cx.global_mut::<Shell>();
            shell.opening = false;
            match result {
                Ok((handle, _)) => shell.window = Some(handle),
                Err(err) => {
                    log::error!("Open window: {err:#}");
                    if !shell.has_tray {
                        quit(cx);
                    }
                }
            }
        });
    })
    .detach();
}

fn show_window(cx: &mut App) {
    match cx.global::<Shell>().window {
        Some(handle) => {
            if let Err(err) = handle.update(cx, |_, window, _| window.activate_window()) {
                log::warn!("Activate window: {err:#}");
            }
        }
        None => open_window(cx),
    }
}

fn toggle_window(cx: &mut App) {
    match cx.global::<Shell>().window {
        Some(handle) => {
            if let Err(err) = handle.update(cx, |_, window, cx| {
                ui::remember_bounds(window, cx);
                window.remove_window();
            }) {
                log::warn!("Close window: {err:#}");
            }
        }
        None => open_window(cx),
    }
}

fn dispatch(event: BackendEvent, cx: &mut App) {
    match event {
        BackendEvent::ShowWindow => show_window(cx),
        BackendEvent::ToggleWindow => toggle_window(cx),
        BackendEvent::Quit => quit(cx),
        other => {
            let model = cx.global::<Shell>().model.clone();
            model.update(cx, |model, cx| model.handle_backend_event(other, cx));
        }
    }
}

fn main() {
    let data_dir = paths::data_dir();
    logging::init(data_dir.as_deref());
    let Some(data_dir) = data_dir else {
        log::error!("No data directory available");
        std::process::exit(1);
    };

    log::info!("started, version {}", env!("CARGO_PKG_VERSION"));

    // Backend threads report through this channel.
    let (sender, mut receiver) = mpsc::unbounded::<BackendEvent>();
    let sink: EventSink = Arc::new(move |event| {
        // The receiver only goes away at exit.
        sender.unbounded_send(event).ok();
    });
    let backend = match Backend::start(&data_dir, Arc::clone(&sink)) {
        Ok(backend) => backend,
        Err(err) => {
            log::error!("Start backend: {err}");
            std::process::exit(1);
        }
    };
    let settings = settings::load(&data_dir);

    gpui_kit::application()
        .with_assets(AppAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::theme::apply(cx);
            cx.set_global(Lang(settings.effective_locale()));

            let tray = lyra_music_lib::tray::create_tray(sink, Arc::clone(backend.player()));
            let has_tray = tray.is_some();
            // The tray icon lives as long as its handle.
            std::mem::forget(tray);

            let model = cx.new(|cx| AppModel::new(Arc::clone(&backend), data_dir, settings, cx));
            cx.set_global(Shell {
                model,
                backend,
                window: None,
                opening: false,
                has_tray,
            });
            open_window(cx);

            cx.on_window_closed(|cx, _| {
                AppModel::window_closed(cx);
                let shell = cx.global_mut::<Shell>();
                shell.window = None;
                if !shell.has_tray {
                    quit(cx);
                }
            })
            .detach();

            cx.spawn(async move |cx| {
                while let Some(event) = receiver.next().await {
                    cx.update(|cx| dispatch(event, cx));
                }
            })
            .detach();
        });
}
