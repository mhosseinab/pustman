//! The WebSocket editor layout v2 (Figma page 105:22): the composer footer's Send waits
//! for a connection and Ctrl/Cmd-Enter sends, the Disconnect popover closes with its
//! code and reason, the saved popover loads and sends, the log's filters narrow its
//! rows, and the Settings tab holds the close defaults.

use std::collections::BTreeMap;

use api_model::{Auth, ItemId, SessionEvent, WebSocketRequest};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use response_viewer::session_store::SessionDirection;
use ui::test_support::{draw_window, init_test};
use websocket_client::frames::CloseInitiator;
use websocket_client::test_echo_server::TestEchoServer;

use super::{
    ComposerKind, ConnectionState, DISCONNECT_POPOVER_SELECTOR, SAVED_POPOVER_SELECTOR,
    SETTINGS_CLOSING_SELECTOR, SETTINGS_TAB_INDEX, WebSocketEditor,
};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime")
}

fn open_editor<'a>(
    runtime: &tokio::runtime::Runtime,
    url: String,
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
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    let request = WebSocketRequest {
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
    };
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request, window, cx));
    draw_window(cx);
    (editor, cx)
}

async fn connect(editor: &Entity<WebSocketEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.connect(window, cx)));
    cx.condition(editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Connected { .. })
    })
    .await;
    draw_window(cx);
}

fn received_texts(editor: &Entity<WebSocketEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        editor
            .read(cx)
            .store()
            .read(cx)
            .events()
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Received(message) => {
                    Some(String::from_utf8_lossy(message.payload.bytes()).into_owned())
                }
                _ => None,
            })
            .collect()
    })
}

fn focus_composer(editor: &Entity<WebSocketEditor>, text: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text(text, cx));
        let handle = composer.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    draw_window(cx);
}

#[gpui::test]
async fn test_secondary_enter_sends_only_once_connected(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);

    focus_composer(&editor, "early", cx);
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    assert!(
        cx.read(|cx| editor.read(cx).inline_error().is_some()),
        "Send before connecting says why nothing was sent"
    );

    connect(&editor, cx).await;
    focus_composer(&editor, "hello", cx);
    cx.simulate_keystrokes("secondary-enter");
    cx.condition(&editor, |editor, cx| {
        editor.store().read(cx).events().iter().any(|event| {
            matches!(event, SessionEvent::Received(message) if message.payload.bytes() == b"hello")
        })
    })
    .await;
    assert_eq!(received_texts(&editor, cx), vec![String::from("hello")]);
}

#[gpui::test]
async fn test_disconnect_popover_closes_with_its_code_and_reason(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);
    connect(&editor, cx).await;

    cx.update(|window, cx| {
        let (code, reason) = {
            let editor = editor.read(cx);
            (
                editor.default_close_code_input().clone(),
                editor.default_close_reason_input().clone(),
            )
        };
        code.update(cx, |input, cx| input.set_text("4001", cx));
        reason.update(cx, |input, cx| input.set_text("bye now", cx));
        editor.update(cx, |editor, cx| editor.open_disconnect(window, cx));
    });
    draw_window(cx);
    assert!(cx.debug_bounds(DISCONNECT_POPOVER_SELECTOR).is_some());
    assert_eq!(
        cx.read(|cx| editor.read(cx).close_code_input().read(cx).text()),
        "4001",
        "the popover starts from the Settings tab's default"
    );

    // Focus is in the code field: Enter confirms.
    cx.simulate_keystrokes("enter");
    cx.condition(&editor, |editor, _| {
        matches!(editor.state(), ConnectionState::Closed { .. })
    })
    .await;
    assert_eq!(
        cx.read(|cx| editor.read(cx).state().clone()),
        ConnectionState::Closed {
            initiator: CloseInitiator::Client,
            code: Some(4001),
            reason: String::from("bye now"),
        }
    );
    draw_window(cx);
    assert!(cx.debug_bounds(DISCONNECT_POPOVER_SELECTOR).is_none());
}

#[gpui::test]
async fn test_escape_cancels_the_disconnect_popover(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);
    connect(&editor, cx).await;
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_disconnect(window, cx)));
    draw_window(cx);
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| editor.read(cx).is_disconnect_open()));
    assert!(matches!(
        cx.read(|cx| editor.read(cx).state().clone()),
        ConnectionState::Connected { .. }
    ));
}

#[gpui::test]
async fn test_saved_popover_loads_and_sends_a_saved_message(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_composer_kind(ComposerKind::Json, cx)
        });
        let composer = editor.read(cx).composer_input().clone();
        composer.update(cx, |area, cx| area.set_text(r#"{"ping":1}"#, cx));
        editor.update(cx, |editor, cx| editor.save_composed_message("Ping", cx));
        editor.update(cx, |editor, cx| {
            editor.set_composer_kind(ComposerKind::Text, cx)
        });
        composer.update(cx, |area, cx| area.set_text("other", cx));
    });
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.toggle_saved(window, cx)));
    draw_window(cx);
    assert!(cx.debug_bounds(SAVED_POPOVER_SELECTOR).is_some());

    cx.update(|_window, cx| {
        let list = editor.read(cx).saved_messages().clone();
        list.update(cx, |list, cx| list.load(0, cx));
    });
    cx.read(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.composer_input().read(cx).text(), r#"{"ping":1}"#);
        assert_eq!(editor.composer_kind(), ComposerKind::Json);
    });

    connect(&editor, cx).await;
    cx.update(|_window, cx| {
        let list = editor.read(cx).saved_messages().clone();
        list.update(cx, |list, cx| list.send(0, cx));
    });
    cx.condition(&editor, |editor, cx| {
        editor
            .store()
            .read(cx)
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Received(_)))
    })
    .await;
    assert_eq!(
        received_texts(&editor, cx),
        vec![String::from(r#"{"ping":1}"#)]
    );
}

#[gpui::test]
async fn test_log_filters_narrow_the_rows(cx: &mut TestAppContext) {
    let runtime = runtime();
    let server = TestEchoServer::start(runtime.handle()).expect("the echo server");
    let (editor, cx) = open_editor(&runtime, server.url("/"), cx);
    connect(&editor, cx).await;
    focus_composer(&editor, "hi", cx);
    cx.update(|_window, cx| editor.update(cx, |editor, cx| editor.send_message(cx)));
    cx.condition(&editor, |editor, cx| {
        editor
            .store()
            .read(cx)
            .events()
            .iter()
            .any(|event| matches!(event, SessionEvent::Received(_)))
    })
    .await;
    let log = cx.read(|cx| editor.read(cx).log().clone());
    assert!(cx.read(|cx| log.read(cx).has_compact_toolbar()));
    let listed = |cx: &mut VisualTestContext| {
        cx.read(|cx| editor.read(cx).store().read(cx).filtered().len())
    };
    let all = listed(cx);

    log.update(cx, |log, cx| {
        log.set_direction(Some(SessionDirection::Sent), cx)
    });
    assert_eq!(listed(cx), 1, "Sent shows the one sent message");
    log.update(cx, |log, cx| log.set_direction(None, cx));
    assert_eq!(listed(cx), all);

    cx.update(|window, cx| log.update(cx, |log, cx| log.open_filter_menu(window, cx)));
    draw_window(cx);
    assert!(
        cx.debug_bounds(response_viewer::log_toolbar::compact::FILTER_MENU_SELECTOR)
            .is_some()
    );
    log.update(cx, |log, cx| {
        log.toggle_hidden_kind(api_model::SessionMessageKind::Text, cx)
    });
    assert_eq!(listed(cx), all - 2, "unchecking Text hides the text rows");
}

#[gpui::test]
fn test_settings_tab_holds_the_close_defaults(cx: &mut TestAppContext) {
    let runtime = runtime();
    let (editor, cx) = open_editor(&runtime, String::from("ws://127.0.0.1:9/"), cx);
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.active_tab = SETTINGS_TAB_INDEX;
            cx.notify();
        })
    });
    draw_window(cx);
    assert!(cx.debug_bounds(SETTINGS_CLOSING_SELECTOR).is_some());
    assert_eq!(
        cx.read(|cx| editor.read(cx).default_close_code_input().read(cx).text()),
        "1000",
        "a normal closure is the default"
    );
}
