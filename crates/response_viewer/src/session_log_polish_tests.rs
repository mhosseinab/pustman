//! ws-polish: system events carry the time the log saw them, and a text frame that is a
//! JSON document reads, expands and pretty-prints as JSON.

use api_model::{
    ConnectionDetails, Message, Payload, ProtocolFields, SecretValues, SessionEvent,
    SessionMessageKind,
};
use gpui::{AppContext as _, TestAppContext};
use ui::test_support::{draw_window, init_test};

use super::{SessionLog, looks_like_json};
use crate::session_store::SessionStore;

fn text(payload: &str) -> SessionEvent {
    SessionEvent::Received(Message {
        at: 1_700_000_000_000,
        kind: SessionMessageKind::Text,
        size: payload.len() as u64,
        payload: Payload::Inline(payload.as_bytes().to_vec()),
        fields: ProtocolFields::None,
    })
}

fn connected() -> SessionEvent {
    SessionEvent::Connected {
        details: ConnectionDetails {
            request_headers: Vec::new(),
            response_status: Some(101),
            response_headers: Vec::new(),
            protocol: None,
        },
    }
}

#[test]
fn test_only_whole_json_documents_look_like_json() {
    assert!(looks_like_json(br#" {"op":"ack"}"#));
    assert!(looks_like_json(b"[1,2]"));
    assert!(!looks_like_json(b"subscribe orders"));
    assert!(!looks_like_json(b"{not json"));
    assert!(!looks_like_json(b"42"));
}

#[gpui::test]
fn test_event_rows_show_a_timestamp_and_json_text_expands_pretty(cx: &mut TestAppContext) {
    cx.update(init_test);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime");
    let mut store = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for event in [connected(), text(r#"{"op":"ack","id":"ord_1042"}"#)] {
            store.push(event).await.expect("the push succeeds");
        }
    });
    let (log, cx) = cx.add_window_view(|_, cx| {
        let store = cx.new(|_| store);
        SessionLog::new(store, cx)
    });
    draw_window(cx);
    let (event_row, message_row) = cx.read(|cx| {
        let log = log.read(cx);
        (
            log.summary(0, cx).expect("the event row"),
            log.summary(1, cx).expect("the message row"),
        )
    });
    assert!(!event_row.time.is_empty(), "an EVENT row shows its time");
    assert_eq!(
        event_row.time.len(),
        message_row.time.len(),
        "both time columns use one format, so the text columns line up"
    );
    assert_eq!(
        message_row.kind.as_ref(),
        "JSON",
        "JSON text is labelled JSON"
    );

    log.update(cx, |log, cx| log.toggle(1, cx));
    cx.run_until_parked();
    draw_window(cx);
    let detail = cx
        .read(|cx| log.read(cx).detail_text(1))
        .expect("the row is expanded");
    assert!(
        detail.iter().any(|line| line.trim() == r#""op": "ack","#),
        "the payload is pretty-printed: {detail:?}"
    );
}
