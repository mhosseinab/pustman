//! A cURL import replaces the request, so the last send's errors — the TLS failure's
//! "Disable verification" offer included — no longer describe what the tab shows.

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, ClipboardItem, OperatingSystem, TestAppContext};
use http_engine::{FakeTransport, HttpClient, TransportError};
use ui::test_support::{draw_window, init_test};

use crate::RequestEditor;
use crate::send::{TLS_OFFER_SELECTOR, set_http_client};

#[gpui::test]
fn test_a_curl_import_clears_the_tls_offer_of_the_replaced_request(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_error(
        Duration::ZERO,
        TransportError::Tls {
            reason: String::from("self-signed certificate"),
        },
    );
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        set_http_client(client, cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.test/ping");
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)));
    draw_window(cx);
    let mac = cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac;

    cx.simulate_keystrokes(if mac { "cmd-enter" } else { "ctrl-enter" });
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(TLS_OFFER_SELECTOR).is_some(),
        "the TLS failure offers to disable verification"
    );

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)));
    cx.write_to_clipboard(ClipboardItem::new_string(String::from(
        "curl 'https://api.example.com/users'",
    )));
    cx.simulate_keystrokes(if mac { "cmd-v" } else { "ctrl-v" });
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().url.clone()),
        "https://api.example.com/users",
        "the paste imported the command"
    );
    assert!(
        cx.debug_bounds(TLS_OFFER_SELECTOR).is_none(),
        "the replaced request's TLS offer is gone with it"
    );
}
