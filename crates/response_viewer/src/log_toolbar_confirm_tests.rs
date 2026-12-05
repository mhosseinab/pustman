//! The Message log's Clear confirm floats at the Clear button that asked: it
//! sits just under that button, right-aligned with it, Cancel takes focus, and Escape
//! keeps every message.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, px, size};
use pustman_actions::message_log::Clear;
use ui::components::confirm_popover::CONFIRM_POPOVER_SELECTOR;
use ui::test_support::{draw_window, init_test};

use super::CLEAR_BUTTON_SELECTOR;
use crate::session_log::SessionLog;
use crate::session_store::SessionStore;

fn sent(index: u64) -> SessionEvent {
    let payload = format!("message {index}").into_bytes();
    SessionEvent::Sent(Message {
        at: 1_700_000_000_000 + index,
        kind: SessionMessageKind::Text,
        size: payload.len() as u64,
        payload: Payload::Inline(payload),
        fields: ProtocolFields::None,
    })
}

fn open_log(
    cx: &mut TestAppContext,
) -> (
    Entity<SessionLog>,
    Entity<SessionStore>,
    &mut VisualTestContext,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for index in 0..8 {
            store
                .push(sent(index))
                .await
                .expect("the push must succeed");
        }
    });
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        SessionLog::new_in(store, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(700.)));
    let store = cx.read(|cx| log.read(cx).store().clone());
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    draw_window(cx);
    cx.dispatch_action(Clear);
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| log.read(cx).is_confirming_clear()),
        "Clear asks first"
    );
    (log, store, cx)
}

#[gpui::test]
fn test_clear_confirm_floats_right_under_the_clear_button(cx: &mut TestAppContext) {
    let (_log, _store, cx) = open_log(cx);
    let button = cx
        .debug_bounds(CLEAR_BUTTON_SELECTOR)
        .expect("the Clear button is drawn");
    let confirm = cx
        .debug_bounds(CONFIRM_POPOVER_SELECTOR)
        .expect("the confirm is drawn");
    let gap = confirm.top() - button.bottom();
    assert!(
        gap >= px(0.) && gap <= px(8.),
        "confirm {confirm:?} must sit right under Clear {button:?}"
    );
    assert!(
        (confirm.right() - button.right()).abs() <= px(8.),
        "confirm {confirm:?} must line up with Clear's trailing edge {button:?}"
    );
}

#[gpui::test]
fn test_escape_in_the_clear_confirm_keeps_every_message(cx: &mut TestAppContext) {
    let (log, store, cx) = open_log(cx);
    let cancel_focused =
        cx.update(|window, cx| log.read(cx).toolbar.cancel_focus.is_focused(window));
    assert!(cancel_focused, "Cancel is the safe default focus");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw_window(cx);
    assert!(!cx.read(|cx| log.read(cx).is_confirming_clear()));
    assert_eq!(cx.read(|cx| store.read(cx).len()), 8);
    assert!(
        cx.debug_bounds(CONFIRM_POPOVER_SELECTOR).is_none(),
        "the confirm is gone after Escape"
    );
}
