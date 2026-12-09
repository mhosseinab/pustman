//! A Clear the jar refuses removes nothing, so its confirmation stays open over the
//! error instead of closing as if it had worked.

use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext};
use http_engine::CookieJar;
use pustman_actions::cookies::Manage;
use storage::LocalStore;
use ui::test_support::{draw_window, init_test, press_key};
use url::Url;
use workspace::Workspace;

use super::{CookieDialog, CookieDialogInputs, install_inputs};

const API_DOMAIN: &str = "api.example.test";

fn press_focused(focus_handle: gpui::FocusHandle, cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);
}

fn open_dialog(
    jar: Arc<Mutex<CookieJar>>,
    cx: &mut TestAppContext,
) -> (Entity<CookieDialog>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    cx.update(|_window, cx| {
        install_inputs(
            cx,
            CookieDialogInputs {
                workspace_id: "workspace-a".to_string(),
                store: Arc::new(Mutex::new(store)),
                jar,
            },
        )
    });
    cx.dispatch_action(Manage);
    cx.run_until_parked();
    draw_window(cx);
    let dialog = cx
        .read(|cx| {
            workspace.read_with(cx, |workspace: &Workspace, _| {
                workspace.modal_layer().active_modal::<CookieDialog>()
            })
        })
        .expect("dispatching cookies::Manage opens the dialog");
    (dialog, cx)
}

#[gpui::test]
fn test_a_refused_clear_keeps_its_confirmation_open_with_the_error(cx: &mut TestAppContext) {
    let mut jar = CookieJar::new();
    jar.store_response_cookies(
        &Url::parse("https://api.example.test/").expect("the fixture URL parses"),
        &["sid=token-REDACTED-root; Path=/".to_string()],
    );
    let jar = Arc::new(Mutex::new(jar));
    let (dialog, cx) = open_dialog(Arc::clone(&jar), cx);

    let clear = cx
        .read(|cx| dialog.read_with(cx, |dialog, _| dialog.clear_focus_handle(API_DOMAIN)))
        .expect("the domain header has a Clear button");
    press_focused(clear, cx);
    // A writer that panicked while holding the jar leaves its lock poisoned: every
    // change through it is refused.
    let poisoner = Arc::clone(&jar);
    let poisoned = std::thread::spawn(move || {
        let _held = poisoner.lock();
        panic!("poison the jar lock");
    })
    .join();
    assert!(poisoned.is_err(), "the writer panicked holding the lock");

    let confirm = cx
        .read(|cx| dialog.read_with(cx, |dialog, _| dialog.clear_confirm_focus_handle()))
        .expect("the Clear prompt is open");
    press_focused(confirm, cx);

    assert!(
        cx.read(|cx| dialog.read_with(cx, |dialog, _| dialog.clear_confirm_focus_handle()))
            .is_some(),
        "the refused clear's confirmation stays open"
    );
    assert!(
        cx.read(|cx| dialog.read_with(cx, |dialog, _| dialog.error.is_some())),
        "the refusal is shown"
    );
}
