//! The Socket.IO version picker: the revision round-trips through `.socketio.json`,
//! a file without it loads as v4, and v2 disables the auth payload with a reason.

use api_model::SocketIoRequest;
use gpui::{Focusable as _, TestAppContext};
use ui::test_support::{draw_window, init_test};
use websocket_client::socketio_version::SocketIoVersion;

use super::{VERSION_KEY, auth_disabled_reason, set_version, version_of};
use crate::socketio_editor::SocketIoEditor;

const SAVED_WITHOUT_VERSION: &str = r#"{
  "id": "01ARZ3NDEKTSV4RRFFQ69G5FB9",
  "name": "Chat",
  "url": "http://localhost:3000"
}"#;

fn saved_request() -> SocketIoRequest {
    serde_json::from_str(SAVED_WITHOUT_VERSION).expect("an older .socketio.json parses")
}

#[test]
fn version_round_trips_in_socketio_json() {
    for version in [
        SocketIoVersion::V2,
        SocketIoVersion::V3,
        SocketIoVersion::V4,
    ] {
        let mut request = saved_request();
        set_version(&mut request, version);
        let json = serde_json::to_string(&request).expect("the request serializes");
        assert!(
            json.contains(&format!("\"{VERSION_KEY}\"")),
            "the version is written to the file: {json}"
        );
        let loaded: SocketIoRequest = serde_json::from_str(&json).expect("the file reloads");
        assert_eq!(version_of(&loaded), version, "{json}");
    }
}

#[test]
fn missing_version_loads_as_v4() {
    let request = saved_request();
    assert!(!request.extra.contains_key(VERSION_KEY));
    assert_eq!(version_of(&request), SocketIoVersion::V4);
    assert_eq!(auth_disabled_reason(SocketIoVersion::V4), None);
}

#[gpui::test]
async fn auth_disabled_for_v2_with_reason(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|window, cx| SocketIoEditor::new(saved_request(), window, cx));
    draw_window(cx);
    assert_eq!(cx.read(|cx| editor.read(cx).auth_disabled_reason()), None);

    // Choosing the first segment ("Socket.IO v2") runs the picker's own selection path.
    cx.update(|_window, cx| {
        let bar = editor.read(cx).version_bar().clone();
        bar.update(cx, |bar, cx| bar.set_selected(0, cx));
    });
    cx.run_until_parked();
    draw_window(cx);

    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.version(), SocketIoVersion::V2);
        assert_eq!(version_of(editor.draft()), SocketIoVersion::V2);
        let reason = editor
            .auth_disabled_reason()
            .expect("v2 disables the auth payload with a reason");
        assert!(reason.contains("Socket.IO v2"), "{reason}");
        assert!(
            reason.contains("v4"),
            "the reason names the way out: {reason}"
        );
    });
    // A disabled auth payload cannot be typed into.
    cx.update(|window, cx| {
        let area = editor.read(cx).auth_payload_input().clone();
        window.focus(&area.read(cx).focus_handle(cx), cx);
    });
    cx.simulate_input("{}");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| editor.read(cx).auth_payload_input().read(cx).text()),
        "",
        "the read-only auth payload ignores typing"
    );
}
