//! The window opener: `pustman` is the library holding the init order; this file runs the
//! app, calls [`pustman::init`] and opens the one workspace window. With
//! `PUSTMAN_STARTUP_TRACE=1` it prints `startup_ms=<n>` to stderr at the first painted
//! frame, so REQ-NFR-02's launch-to-interactive budget (docs/PRD.md) can be measured.

// A release build on Windows is a GUI program: without this it opens a console window
// beside the app. Debug builds keep the console for logs and the startup trace.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::Instant;

use gpui::{
    App, AppContext, AsyncApp, Bounds, Task, TitlebarOptions, WindowBounds, WindowHandle,
    WindowOptions, px, size,
};
use workspace::Workspace;

fn main() {
    let started = Instant::now();
    let startup_trace = std::env::var("PUSTMAN_STARTUP_TRACE").is_ok_and(|value| value == "1");

    gpui_platform::application()
        .with_assets(ui::assets())
        .run(move |cx| {
            pustman::init(cx);
            let opening = open_workspace(cx, startup_trace, started);
            cx.spawn(async move |cx| {
                if let Err(error) = attach_workspace(opening, cx).await {
                    // There is no window to show a toast on, so stderr is the only report left.
                    eprintln!("pustman: could not open the workspace window: {error}");
                    std::process::exit(1);
                }
            })
            .detach();
        });
}

/// Open the workspace window and wire the shell to it: the problems the init order found
/// become error toasts on this window (AGENTS.md: errors reach the user), and closing it
/// quits the app — a windowed app has no meaning without its one window.
/// The smallest window the shell stays coherent in: the 248 px sidebar and its
/// 48 px rail beside the 420 px center minimum, and a URL row, editor and response
/// strip under the title bar. Postman's own floor is in the same range.
const MIN_WINDOW_WIDTH_PX: f32 = 720.;
const MIN_WINDOW_HEIGHT_PX: f32 = 480.;

fn open_workspace(
    cx: &mut App,
    startup_trace: bool,
    started: Instant,
) -> Task<anyhow::Result<WindowHandle<Workspace>>> {
    cx.on_window_closed(|cx, _window_id| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
    let icon = match pustman::app_icon::window_icon() {
        Ok(icon) => Some(icon),
        Err(error) => {
            pustman::StartupProblems::push(
                cx,
                format!("the app icon could not be loaded: {error}"),
            );
            None
        }
    };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Pustman".into()),
                ..Default::default()
            }),
            app_id: Some(pustman::app_icon::APP_ID.to_owned()),
            icon,
            window_min_size: Some(size(px(MIN_WINDOW_WIDTH_PX), px(MIN_WINDOW_HEIGHT_PX))),
            ..Default::default()
        },
        move |window, cx| {
            let workspace = cx.new(|cx| Workspace::new(window, cx));
            if startup_trace {
                window.on_next_frame(move |_window, _cx| {
                    eprintln!("startup_ms={}", started.elapsed().as_millis());
                });
            }
            workspace
        },
    )
}

/// Once the window `opening` resolves to is open, point the startup problems at its
/// workspace and bring the app to the front.
async fn attach_workspace(
    opening: Task<anyhow::Result<WindowHandle<Workspace>>>,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let window = opening.await?;
    cx.update(|cx| {
        let workspace = window.entity(cx)?;
        pustman::StartupProblems::attach_workspace(&workspace, cx);
        cx.activate(true);
        Ok(())
    })
}
