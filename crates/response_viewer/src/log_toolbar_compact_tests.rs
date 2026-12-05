//! The WebSocket log's compact toolbar: the segmented control and the Filter popover's
//! type checkboxes narrow the listed rows, Escape closes the popover, and the popover's
//! ping/pong switch reports to the host.

use std::cell::Cell;
use std::rc::Rc;

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};

use super::FILTER_MENU_SELECTOR;
use crate::session_log::SessionLog;
use crate::session_store::{SessionDirection, SessionStore};

fn message(index: u64, kind: SessionMessageKind, sent: bool) -> SessionEvent {
    let payload = format!("message {index}").into_bytes();
    let message = Message {
        at: 1_700_000_000_000 + index,
        kind,
        size: payload.len() as u64,
        payload: Payload::Inline(payload),
        fields: ProtocolFields::None,
    };
    if sent {
        SessionEvent::Sent(message)
    } else {
        SessionEvent::Received(message)
    }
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
        for (index, (kind, sent)) in [
            (SessionMessageKind::Text, true),
            (SessionMessageKind::Json, false),
            (SessionMessageKind::Binary, false),
            (SessionMessageKind::Text, false),
        ]
        .into_iter()
        .enumerate()
        {
            store
                .push(message(index as u64, kind, sent))
                .await
                .expect("the push must succeed");
        }
    });
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        let mut log = SessionLog::new_in(store, window, cx);
        log.use_compact_toolbar(cx);
        log
    });
    let store = cx.read(|cx| log.read(cx).store().clone());
    draw_window(cx);
    (log, store, cx)
}

fn listed(store: &Entity<SessionStore>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| store.read(cx).filtered().len())
}

#[gpui::test]
fn test_segmented_control_shows_one_direction_or_all(cx: &mut TestAppContext) {
    let (log, store, cx) = open_log(cx);
    assert_eq!(listed(&store, cx), 4);
    log.update(cx, |log, cx| {
        log.set_direction(Some(SessionDirection::Received), cx)
    });
    assert_eq!(listed(&store, cx), 3, "Received lists only received rows");
    log.update(cx, |log, cx| {
        log.set_direction(Some(SessionDirection::Sent), cx)
    });
    assert_eq!(listed(&store, cx), 1, "Sent lists only sent rows");
    log.update(cx, |log, cx| log.set_direction(None, cx));
    assert_eq!(listed(&store, cx), 4, "All lists every row again");
}

#[gpui::test]
fn test_filter_menu_type_checkboxes_hide_rows_and_reset_shows_them(cx: &mut TestAppContext) {
    let (log, store, cx) = open_log(cx);
    cx.update(|window, cx| log.update(cx, |log, cx| log.open_filter_menu(window, cx)));
    draw_window(cx);
    assert!(
        cx.debug_bounds(FILTER_MENU_SELECTOR).is_some(),
        "the Filter popover is drawn"
    );

    log.update(cx, |log, cx| {
        log.toggle_hidden_kind(SessionMessageKind::Text, cx)
    });
    assert_eq!(
        listed(&store, cx),
        2,
        "unchecking Text hides both text rows"
    );
    log.update(cx, |log, cx| {
        log.toggle_hidden_kind(SessionMessageKind::Binary, cx)
    });
    assert_eq!(listed(&store, cx), 1, "only the JSON row is left");

    cx.update(|window, cx| log.update(cx, |log, cx| log.reset_filters(window, cx)));
    assert_eq!(listed(&store, cx), 4, "Reset filters shows every type");
}

#[gpui::test]
fn test_escape_closes_the_filter_menu(cx: &mut TestAppContext) {
    let (log, _store, cx) = open_log(cx);
    cx.update(|window, cx| log.update(cx, |log, cx| log.open_filter_menu(window, cx)));
    draw_window(cx);
    cx.simulate_keystrokes("escape");
    draw_window(cx);
    assert!(!cx.read(|cx| log.read(cx).is_filter_menu_open()));
    assert!(cx.debug_bounds(FILTER_MENU_SELECTOR).is_none());
}

#[gpui::test]
fn test_ping_pong_switch_reports_to_the_host(cx: &mut TestAppContext) {
    let (log, _store, cx) = open_log(cx);
    let heard = Rc::new(Cell::new(None));
    log.update(cx, |log, cx| {
        let heard = heard.clone();
        log.set_control_frames(false, move |show, _window, _cx| heard.set(Some(show)), cx)
    });
    cx.update(|window, cx| log.update(cx, |log, cx| log.open_filter_menu(window, cx)));
    draw_window(cx);
    let switch = ui::components::toggle::toggle_label_selector("Show ping/pong");
    let bounds = cx
        .debug_bounds(Box::leak(switch.into_boxed_str()))
        .expect("the switch is in the popover");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    assert_eq!(heard.get(), Some(true), "the switch turns ping/pong on");
}
