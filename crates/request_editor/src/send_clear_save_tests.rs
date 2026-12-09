//! A new send clears the response region without replacing the viewer behind it: a
//! "Save body" still waiting at its dialog when the user sends again survives the
//! clear and writes the earlier response's exact bytes.

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Focusable as _, TestAppContext};
use http_engine::{FakeTransport, HttpClient};
use pustman_actions::response::SaveBody;
use ui::test_support::{draw_window, init_test};

use super::set_http_client;
use crate::RequestEditor;

/// The first response's body: what the save must write.
const FIRST_BODY: &str = "{\n  \"first\": true\n}\n";

#[gpui::test]
fn test_a_second_send_keeps_the_viewer_and_its_in_flight_body_save(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_millis(10), 200, FIRST_BODY);
    transport.push_response(Duration::from_secs(2), 201, "second");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        let mut request = crate::new_request::fresh_request();
        request.url = String::from("https://example.test/items");
        RequestEditor::new(request, window, cx)
    });
    cx.update(|window, _cx| window.activate_window());

    editor.update(cx, |editor, cx| editor.start_send(cx));
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    draw_window(cx);
    let viewer = cx.read(|cx| editor.read(cx).response_view().clone());
    assert_eq!(
        cx.read(|cx| editor.read(cx).status_line().map(|line| line.status)),
        Some(200),
        "the first response landed"
    );

    // The save waits at the platform dialog when the user sends again.
    cx.update(|window, cx| {
        let focus = viewer.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    cx.dispatch_action(SaveBody);
    editor.update(cx, |editor, cx| editor.start_send(cx));
    cx.run_until_parked();
    draw_window(cx);

    assert!(cx.read(|cx| editor.read(cx).is_sending()));
    assert_eq!(
        cx.read(|cx| editor.read(cx).response_view().entity_id()),
        viewer.entity_id(),
        "the clear keeps the same viewer entity, and with it the save task"
    );
    assert!(
        cx.read(|cx| viewer.read(cx).response().is_none()),
        "the earlier response is no longer shown"
    );

    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let target = directory.path().join("first-body.json");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    let saved = std::fs::read(&target).expect("the save survives the second send");
    assert_eq!(
        saved,
        FIRST_BODY.as_bytes(),
        "the file holds the first response's exact bytes"
    );

    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| editor.read(cx).status_line().map(|line| line.status)),
        Some(201),
        "the second response lands in the same viewer"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).response_view().entity_id()),
        viewer.entity_id()
    );
}
