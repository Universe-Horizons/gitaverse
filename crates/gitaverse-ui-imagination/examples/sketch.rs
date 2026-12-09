//! Imagination on its own, for manual testing:
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example sketch -- /path/to/repo [--new]
//! ```
//!
//! `--new` creates a drawing and opens it straight away, then prints the pen-pressure status
//! to stderr (a smoke check of the editor and the `XInput2` side channel, e.g. under
//! `xvfb-run`).
//!
//! Opens a window with the gallery of `/path/to/repo/.imagination/` (the current directory
//! when no path is given), read and written through the OS port as in the app. The
//! pen-pressure source in use is shown in the editor's top bar.

#![allow(clippy::print_stderr, clippy::exit, reason = "a developer example")]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_repo::PortImaginationFs;
use gitaverse_ui_theme::Assets;
use gpui::{AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let open_new = args.iter().any(|a| a == "--new");
    let repo = args.iter().find(|a| *a != "--new").map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        PathBuf::from,
    );
    if !repo.is_dir() {
        eprintln!("not a directory: {}", repo.display());
        std::process::exit(2);
    }
    gpui_platform::application()
        .with_assets(Assets::new().with_fallback(gpui_kit_assets::Assets))
        .run(move |cx| {
            gitaverse_ui_theme::init(cx, ThemeKind::Dark);
            let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Gitaverse Imagination".into()),
                        ..TitlebarOptions::default()
                    }),
                    app_id: Some("io.github.Universe_Horizons.Imagination".to_owned()),
                    ..WindowOptions::default()
                },
                move |window, cx| {
                    // The app's file access: the OS port, as gitaverse-desktop injects it.
                    let fs = Arc::new(PortImaginationFs::new(Arc::new(OsFileSystem::new())));
                    let view = cx.new(|cx| ImaginationView::new(&repo, fs, window, cx));
                    if open_new {
                        view.update(cx, |v, cx| {
                            v.new_drawing(
                                None,
                                gitaverse_ui_imagination::model::CanvasSize::DEFAULT,
                                window,
                                cx,
                            );
                        });
                        let watched = view.clone();
                        cx.spawn(async move |cx| {
                            cx.background_executor().timer(Duration::from_secs(2)).await;
                            let status = watched.read_with(cx, |v, _| v.pen_status());
                            eprintln!(
                                "sketch: {}",
                                status.unwrap_or_else(|| "no pen status".to_owned())
                            );
                        })
                        .detach();
                    }
                    cx.new(|cx| gpui_component::Root::new(view, window, cx))
                },
            );
            if let Err(e) = opened {
                eprintln!("could not open the window: {e}");
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
