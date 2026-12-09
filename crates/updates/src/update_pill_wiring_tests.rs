//! The pill wiring remembers which workspaces already have a pill, and forgets a
//! workspace once its window is gone, so the list never outgrows the open windows.

use std::sync::Arc;

use gpui::{TestAppContext, WindowHandle};
use http_engine::{FakeTransport, Transport};
use settings::SettingsStore;
use ui::test_support::init_test;
use workspace::Workspace;

use super::PillWiring;

fn registered(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| cx.global::<PillWiring>().registered.len())
}

#[gpui::test]
fn a_closed_workspace_is_forgotten_by_the_pill_wiring(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let settings_file = dir.path().join("settings.json");
    let shared: Arc<dyn Transport> = Arc::new(transport);
    cx.update(|cx| {
        init_test(cx);
        workspace::init(cx);
        if let Err(error) = SettingsStore::reload(cx, None) {
            panic!("default settings must parse: {error}");
        }
        crate::init(shared, settings_file, cx);
    });

    let window: WindowHandle<Workspace> = cx.add_window(Workspace::new);
    cx.run_until_parked();
    assert_eq!(registered(cx), 1, "the open workspace got its pill");

    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap_or_else(|error| panic!("the window is open: {error}"));
    cx.run_until_parked();

    assert_eq!(registered(cx), 0, "the closed workspace is forgotten");
}
