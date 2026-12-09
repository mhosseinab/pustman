//! A send whose body names a file outside the workspace stops on a bar until the user
//! confirms it; a file the user picked sends without asking.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Body, HttpRequest};
use gpui::{AppContext, Entity, Modifiers, OperatingSystem, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test};

use super::{OUTSIDE_FILE_DISMISS_SELECTOR, OUTSIDE_FILE_SELECTOR, OUTSIDE_FILE_SEND_SELECTOR};
use crate::RequestEditor;
use crate::send::set_http_client;

fn request(file: &str) -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.com/upload");
    request.body = Body::Binary {
        file: file.to_owned(),
        extra: BTreeMap::new(),
    };
    request
}

fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    request: HttpRequest,
) -> (Entity<RequestEditor>, &'a mut VisualTestContext) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    (editor, cx)
}

fn press_send(cx: &mut VisualTestContext) {
    let os = cx.read(|cx| cx.platform_info().os);
    cx.simulate_keystrokes(if os == OperatingSystem::Mac {
        "cmd-enter"
    } else {
        "ctrl-enter"
    });
    cx.run_until_parked();
    draw_window(cx);
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(selector) else {
        panic!("{selector} must be on screen");
    };
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn outside_file(name: &str) -> String {
    std::env::temp_dir()
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[gpui::test]
fn test_an_imported_outside_body_file_is_not_sent_until_confirmed(cx: &mut TestAppContext) {
    let file = outside_file("pustman-outside-upload-example.bin");
    std::fs::write(&file, b"upload-example").expect("the fixture file writes");
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let (_editor, cx) = open_editor(cx, &transport, request(&file));

    press_send(cx);
    assert!(
        cx.debug_bounds(OUTSIDE_FILE_SELECTOR).is_some(),
        "the send asks"
    );
    assert!(transport.requests().is_empty(), "nothing is read or sent");

    click(OUTSIDE_FILE_SEND_SELECTOR, cx);
    assert!(cx.debug_bounds(OUTSIDE_FILE_SELECTOR).is_none());
    assert_eq!(transport.requests().len(), 1, "the confirmed file is sent");
}

#[gpui::test]
fn test_dismissing_the_outside_file_bar_sends_nothing(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let (_editor, cx) = open_editor(cx, &transport, request("../../etc/hosts"));

    press_send(cx);
    click(OUTSIDE_FILE_DISMISS_SELECTOR, cx);
    assert!(cx.debug_bounds(OUTSIDE_FILE_SELECTOR).is_none());
    assert!(transport.requests().is_empty());
}

#[gpui::test]
fn test_a_file_picked_in_the_body_editor_sends_without_asking(cx: &mut TestAppContext) {
    let file = outside_file("pustman-picked-upload-example.bin");
    std::fs::write(&file, b"upload-example").expect("the fixture file writes");
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let (editor, cx) = open_editor(cx, &transport, request(""));
    cx.update(|_window, cx| {
        let body_tab = editor.read(cx).body_tab().clone();
        body_tab.update(cx, |tab, cx| {
            tab.apply_picked_file(
                crate::body_tab::FileTarget::Binary,
                std::path::Path::new(&file),
                cx,
            )
        });
    });
    cx.run_until_parked();

    press_send(cx);
    assert!(cx.debug_bounds(OUTSIDE_FILE_SELECTOR).is_none());
    assert_eq!(transport.requests().len(), 1);
}
