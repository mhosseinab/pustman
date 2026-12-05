//! Saved WebSocket messages (REQ-WS-03): a composed message saved by name lands in the
//! request, Enter on the focused list resends the selected one over a real loopback
//! echo session, and the tab's save writes the list into the request's file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use api_model::{
    Auth, ItemId, MessageKind, ProtocolFields, Request, SessionEvent, WebSocketOpcode,
    WebSocketRequest,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use websocket_client::test_echo_server::TestEchoServer;
use workspace::Item as _;
use workspace_store::ItemBody;

use crate::save::{RequestFile, install};
use crate::websocket_editor::{ComposerKind, ConnectionState, WebSocketEditor};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn request(url: String) -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url,
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    request: WebSocketRequest,
    files: Vec<RequestFile>,
    cx: &'a mut TestAppContext,
) -> (Entity<WebSocketEditor>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let handle = runtime.handle().clone();
    cx.update(|cx| {
        init_test(cx);
        gpui_tokio::init_from_handle(cx, handle);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        install(files, cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

/// Type `text` into the composer in `kind` mode and save it as `name` from the name field.
fn save_as(
    editor: &Entity<WebSocketEditor>,
    kind: ComposerKind,
    text: &str,
    name: &str,
    cx: &mut VisualTestContext,
) {
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.set_composer_kind(kind, cx));
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text(text, cx));
        let list = editor.read(cx).saved_messages().clone();
        let name_input = list.read(cx).name_input().clone();
        name_input.update(cx, |input, cx| input.set_text(name, cx));
        list.update(cx, |list, cx| list.request_save(cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn save_composed_message_by_name(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = open_editor(
        &runtime,
        request(String::from("ws://127.0.0.1:9/")),
        Vec::new(),
        cx,
    );

    save_as(
        &editor,
        ComposerKind::Json,
        r#"{"hello":1}"#,
        "Greeting",
        cx,
    );
    save_as(&editor, ComposerKind::Hex, "00ff", "Bytes", cx);

    cx.read(|cx| {
        let editor = editor.read(cx);
        let saved = &editor.draft().saved_messages;
        assert_eq!(saved.len(), 2, "both messages are saved in the request");
        assert_eq!(saved[0].name, "Greeting");
        assert_eq!(saved[0].kind, MessageKind::Json);
        assert_eq!(saved[0].payload, r#"{"hello":1}"#);
        assert_eq!(saved[1].name, "Bytes");
        assert_eq!(saved[1].kind, MessageKind::Binary);
        assert_eq!(
            crate::saved_messages::composer_kind(&saved[1]),
            ComposerKind::Hex,
            "a binary message keeps its encoding"
        );
        assert!(editor.is_dirty(cx), "saving a message dirties the request");
        assert_eq!(
            editor
                .saved_messages()
                .read(cx)
                .name_input()
                .read(cx)
                .text(),
            "",
            "the name field clears after a save"
        );
    });

    // Saving under an existing name replaces that message rather than adding one.
    save_as(&editor, ComposerKind::Text, "hi", "Greeting", cx);
    cx.read(|cx| {
        let saved = &editor.read(cx).draft().saved_messages;
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].payload, "hi");
        assert_eq!(saved[0].kind, MessageKind::Text);
    });
}

#[gpui::test]
async fn resend_saved_message_with_enter(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server starts");
    let (editor, cx) = open_editor(&runtime, request(server.url("/")), Vec::new(), cx);

    save_as(&editor, ComposerKind::Text, "first", "First", cx);
    save_as(&editor, ComposerKind::Text, "second", "Second", cx);
    // The composer now holds something else: Enter must send the saved payload.
    cx.update(|_window, cx| {
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text("draft", cx));
    });

    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;

    // Focus the list, move up to "First" and press Enter.
    cx.update(|window, cx| {
        let list = editor.read(cx).saved_messages().clone();
        let handle = list.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
    });
    draw_window(cx);
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();

    let echoed = |editor: &WebSocketEditor, cx: &gpui::App| {
        editor
            .store()
            .read(cx)
            .events()
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Received(message) => match message.fields {
                    ProtocolFields::WebSocket {
                        opcode: WebSocketOpcode::Text,
                    } => Some(String::from_utf8_lossy(message.payload.bytes()).into_owned()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    cx.condition(&editor, |editor, cx| !echoed(editor, cx).is_empty())
        .await;
    assert_eq!(
        cx.read(|cx| echoed(editor.read(cx), cx)),
        vec![String::from("first")],
        "Enter resends the selected saved message, not the composer's draft"
    );
    drop(server);
}

#[gpui::test]
fn saved_messages_persist_in_request_file(cx: &mut TestAppContext) {
    let runtime = runtime();
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let request = request(String::from("ws://127.0.0.1:9/"));
    let item = workspace_store::Item {
        body: ItemBody::Request(Request::WebSocket(request.clone())),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let written =
        workspace_store::save_item(directory.path(), &item).expect("the fixture request saves");
    let file = RequestFile {
        root: directory.path().to_path_buf(),
        item: workspace_store::Item {
            path: Some(written.clone()),
            ..item
        },
    };
    let (editor, cx) = open_editor(&runtime, request, vec![file], cx);

    save_as(&editor, ComposerKind::Base64, "AAEC", "Ping", cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| crate::save::save_tab(editor, window, cx))
    });
    cx.run_until_parked();

    let on_disk = std::fs::read(directory.path().join(&written)).expect("the request's file");
    let saved: Request = serde_json::from_slice(&on_disk).expect("the file is the request's JSON");
    let Request::WebSocket(saved) = saved else {
        panic!("the file holds a WebSocket request");
    };
    assert_eq!(saved.saved_messages.len(), 1);
    let message = &saved.saved_messages[0];
    assert_eq!(message.name, "Ping");
    assert_eq!(message.kind, MessageKind::Binary);
    assert_eq!(message.payload, "AAEC");
    assert_eq!(
        crate::saved_messages::composer_kind(message),
        ComposerKind::Base64
    );
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the save clears the dirty dot"
    );

    // Reopened from the file, the list shows the saved message.
    let reopened = cx.update(|window, cx| cx.new(|cx| WebSocketEditor::new(saved, window, cx)));
    cx.read(|cx| {
        let list = reopened.read(cx).saved_messages().read(cx);
        assert_eq!(list.messages().len(), 1);
        assert_eq!(list.messages()[0].name, "Ping");
    });
}
