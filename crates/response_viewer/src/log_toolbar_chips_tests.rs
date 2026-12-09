//! The toolbar's filter chips: a click on a chip narrows the listed rows and turns the
//! chip on, a second click turns it off, a type chip replaces the type chip that was on,
//! and Clear filters lists every row again.

use api_model::{Message, Payload, ProtocolFields, SecretValues, SessionEvent, SessionMessageKind};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use pustman_actions::message_log::ClearFilters;
use ui::components::toggle::toggle_label_selector;
use ui::test_support::{draw_window, init_test};

use crate::session_log::SessionLog;
use crate::session_store::{SessionDirection, SessionFilter};

fn message(index: u64, kind: SessionMessageKind, sent: bool) -> SessionEvent {
    let payload = format!("payload {index}").into_bytes();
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

/// 0 sent text, 1 received text, 2 received JSON, 3 received binary, 4 received event,
/// 5 sent JSON.
fn open_log(cx: &mut TestAppContext) -> (Entity<SessionLog>, &mut VisualTestContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's tokio runtime must build");
    let mut store = crate::session_store::SessionStore::new(SecretValues::new());
    runtime.block_on(async {
        for event in [
            message(0, SessionMessageKind::Text, true),
            message(1, SessionMessageKind::Text, false),
            message(2, SessionMessageKind::Json, false),
            message(3, SessionMessageKind::Binary, false),
            message(4, SessionMessageKind::Event, false),
            message(5, SessionMessageKind::Json, true),
        ] {
            store.push(event).await.expect("the push must succeed");
        }
    });
    cx.update(init_test);
    let (log, cx) = cx.add_window_view(|window, cx| {
        let store = cx.new(|_| store);
        SessionLog::new_in(store, window, cx)
    });
    let handle = cx.read(|cx| log.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    draw_window(cx);
    (log, cx)
}

fn click_chip(label: &str, cx: &mut VisualTestContext) {
    let selector: &'static str = toggle_label_selector(label).leak();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("the {label} chip must be on screen"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn listed(log: &Entity<SessionLog>, cx: &VisualTestContext) -> Vec<usize> {
    cx.read(|cx| log.read(cx).store().read(cx).filtered().to_vec())
}

/// The filter the chips are drawn from: a chip is on when its value is the filter's.
fn filter(log: &Entity<SessionLog>, cx: &VisualTestContext) -> SessionFilter {
    cx.read(|cx| log.read(cx).toolbar.filter.clone())
}

fn row_is_drawn(log: &Entity<SessionLog>, seq: usize, cx: &mut VisualTestContext) -> bool {
    let id = cx.read(|cx| log.read(cx).row_element_id(seq));
    let selector: &'static str = id.to_string().leak();
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn test_clicking_a_direction_chip_lists_only_that_direction_and_toggles_it(
    cx: &mut TestAppContext,
) {
    let (log, cx) = open_log(cx);
    assert_eq!(listed(&log, cx), vec![0, 1, 2, 3, 4, 5]);

    click_chip("Sent", cx);
    assert_eq!(listed(&log, cx), vec![0, 5], "only the sent messages");
    assert_eq!(
        filter(&log, cx).direction,
        Some(SessionDirection::Sent),
        "the Sent chip is on"
    );
    assert!(row_is_drawn(&log, 5, cx));
    assert!(!row_is_drawn(&log, 1, cx), "a received row is gone");

    click_chip("Received", cx);
    assert_eq!(
        listed(&log, cx),
        vec![1, 2, 3, 4],
        "Received replaces Sent: the two directions are one choice"
    );
    assert_eq!(filter(&log, cx).direction, Some(SessionDirection::Received));
    assert!(row_is_drawn(&log, 1, cx));
    assert!(!row_is_drawn(&log, 0, cx));

    click_chip("Received", cx);
    assert_eq!(
        listed(&log, cx),
        vec![0, 1, 2, 3, 4, 5],
        "a second click turns the chip off"
    );
    assert_eq!(filter(&log, cx).direction, None);
}

#[gpui::test]
fn test_clicking_a_type_chip_lists_only_that_type_and_replaces_the_other_type_chip(
    cx: &mut TestAppContext,
) {
    let (log, cx) = open_log(cx);
    for (label, kind, expected) in [
        ("Text", SessionMessageKind::Text, vec![0, 1]),
        ("JSON", SessionMessageKind::Json, vec![2, 5]),
        ("Binary", SessionMessageKind::Binary, vec![3]),
        ("Events", SessionMessageKind::Event, vec![4]),
    ] {
        click_chip(label, cx);
        assert_eq!(
            listed(&log, cx),
            expected,
            "the {label} chip lists its type"
        );
        assert_eq!(
            filter(&log, cx).kind,
            Some(kind),
            "the {label} chip is the one type chip on"
        );
    }
    click_chip("Events", cx);
    assert_eq!(filter(&log, cx).kind, None, "a second click turns it off");
    assert_eq!(listed(&log, cx), vec![0, 1, 2, 3, 4, 5]);
}

#[gpui::test]
fn test_clear_filters_turns_every_chip_off_and_lists_every_row(cx: &mut TestAppContext) {
    let (log, cx) = open_log(cx);
    click_chip("Sent", cx);
    click_chip("JSON", cx);
    assert_eq!(
        listed(&log, cx),
        vec![5],
        "the direction and the type combine"
    );

    cx.dispatch_action(ClearFilters);
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(filter(&log, cx), SessionFilter::default(), "no chip is on");
    assert_eq!(listed(&log, cx), vec![0, 1, 2, 3, 4, 5]);
    assert!(row_is_drawn(&log, 0, cx));
}
