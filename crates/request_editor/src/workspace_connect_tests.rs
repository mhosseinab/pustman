//! What a tab says about the open workspace while the scope wire leaves it unbound
//!: the notice and its action, the picker's and "Set it…"'s labels, the variable
//! line's reason, what the connect confirm says a connection grants, and the
//! kept-unbound marker a saved draft carries.

use std::cell::Cell;
use std::rc::Rc;

use api_model::RequestSettings;
use gpui::TestAppContext;
use serde_json::{Map, Value, json};

use super::{
    ConnectGrant, ConnectHandler, DescribeHandler, KeptUnbound, WorkspaceConnect, plain_text,
};
use crate::restore_binding::{HTTP_DRAFT_FIELD, take_kept_unbound, unwrap, wrap_marked};

fn offer(connected: &Rc<Cell<u32>>) -> WorkspaceConnect {
    let connected = Rc::clone(connected);
    let connect: ConnectHandler = Rc::new(move |_cx| {
        connected.set(connected.get() + 1);
        true
    });
    let describe: DescribeHandler = Rc::new(|_cx| ConnectGrant::of("", None));
    WorkspaceConnect::Offer {
        workspace: "pustman_workspace".to_string(),
        connect,
        describe,
        reason: None,
    }
}

#[test]
fn test_an_offer_names_the_workspace_in_every_label() {
    let state = offer(&Rc::new(Cell::new(0)));
    assert_eq!(
        state.notice().as_deref(),
        Some(
            "This tab isn't connected to pustman_workspace, so it can't use its variables or secrets."
        )
    );
    assert_eq!(
        state.action_label().as_deref(),
        Some("Connect to pustman_workspace")
    );
    assert_eq!(
        state.picker_label().as_deref(),
        Some("Connect to pustman_workspace to use its variables")
    );
    assert_eq!(
        state.set_it_label().as_deref(),
        Some("Connect to pustman_workspace and set it…")
    );
    assert_eq!(
        state.new_secret_label().as_deref(),
        Some("Connect to pustman_workspace and add a secret variable…")
    );
    assert_eq!(
        state.unresolved_message().as_deref(),
        Some("can't be resolved: this tab isn't connected to pustman_workspace.")
    );
}

#[test]
fn test_an_unavailable_tab_says_why_and_offers_no_connect_anywhere() {
    let state = WorkspaceConnect::Unavailable {
        workspace: "pustman_workspace".to_string(),
        kind: KeptUnbound::History,
    };
    assert_eq!(
        state.notice().as_deref(),
        Some(
            "This tab was opened from History recorded in another workspace folder, so it can't use pustman_workspace's variables or secrets."
        )
    );
    assert_eq!(state.kept_unbound(), Some(KeptUnbound::History));
    assert_eq!(state.action_label(), None);
    assert_eq!(state.picker_label(), None);
    assert_eq!(state.set_it_label(), None);
    assert_eq!(state.new_secret_label(), None);
    assert!(!state.is_offer());
}

#[test]
fn test_a_bound_tab_has_no_notice_and_keeps_its_line_wording() {
    let state = WorkspaceConnect::None;
    assert_eq!(state.notice(), None);
    assert_eq!(state.picker_label(), None);
    assert_eq!(state.set_it_label(), None);
    assert_eq!(state.unresolved_message(), None);
}

#[test]
fn test_two_offers_for_one_workspace_show_the_same_thing() {
    let left = offer(&Rc::new(Cell::new(0)));
    let right = offer(&Rc::new(Cell::new(0)));
    assert_eq!(left, right);
    assert_ne!(left, WorkspaceConnect::None);
}

#[test]
fn test_the_grant_names_the_host_and_every_risky_setting() {
    let settings = RequestSettings {
        verify_tls: Some(false),
        keep_authorization: Some(true),
        proxy_bypass: Some(true),
        ..RequestSettings::default()
    };
    let grant = ConnectGrant::of(
        "https://user:pw@api.example.test:8443/v1?q=1",
        Some(&settings),
    );
    assert_eq!(grant.destination, "api.example.test:8443");
    assert_eq!(
        grant.warnings,
        vec![
            "TLS certificate verification is off for this request.".to_string(),
            "The Authorization header is kept across redirects, which can carry it to another host."
                .to_string(),
            "This request bypasses the configured proxy.".to_string(),
        ]
    );
}

#[test]
fn test_the_grant_says_when_a_variable_or_nothing_decides_the_host() {
    assert_eq!(
        ConnectGrant::of("{{base_url}}/users", None).destination,
        "the host {{base_url}} resolves to"
    );
    assert_eq!(
        ConnectGrant::of("https://{{host}}/users", None).destination,
        "the host {{host}} resolves to"
    );
    assert_eq!(
        ConnectGrant::of("  ", None).destination,
        "whatever host you enter (the URL has no host yet)"
    );
    assert!(
        ConnectGrant::of(
            "https://api.example.test",
            Some(&RequestSettings::default())
        )
        .warnings
        .is_empty(),
        "default settings warn about nothing"
    );
}

#[test]
fn test_untrusted_text_is_shown_as_one_plain_line() {
    assert_eq!(
        plain_text("evil\nname\u{202e}txt"),
        "evil\u{fffd}name\u{fffd}txt"
    );
    let long = "w".repeat(100);
    let shown = plain_text(&long);
    assert_eq!(shown.chars().count(), 81);
    assert!(shown.ends_with('…'));
}

fn fields(saved: Option<String>) -> Map<String, Value> {
    match saved.and_then(|saved| serde_json::from_str(&saved).ok()) {
        Some(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

#[test]
fn test_a_kept_unbound_draft_comes_back_with_its_reason_and_no_key() {
    let draft = json!({"id": "request"});
    let mut read = fields(wrap_marked(
        HTTP_DRAFT_FIELD,
        &draft,
        None,
        Some(KeptUnbound::History),
    ));
    assert_eq!(
        take_kept_unbound(&mut read, HTTP_DRAFT_FIELD),
        Some(KeptUnbound::History)
    );
    assert_eq!(unwrap(&mut read, HTTP_DRAFT_FIELD), Some((draft, None)));
}

#[test]
fn test_the_reason_rides_beside_a_workspace_key() {
    let draft = json!({"id": "request"});
    let mut read = fields(wrap_marked(
        HTTP_DRAFT_FIELD,
        &draft,
        Some("workspace.key"),
        Some(KeptUnbound::OtherFolder),
    ));
    assert_eq!(
        take_kept_unbound(&mut read, HTTP_DRAFT_FIELD),
        Some(KeptUnbound::OtherFolder)
    );
    assert_eq!(
        unwrap(&mut read, HTTP_DRAFT_FIELD),
        Some((draft, Some("workspace.key".to_string())))
    );
}

#[test]
fn test_an_unknown_reason_still_keeps_the_tab_from_a_connect() {
    let mut read = match json!({"http_draft": {}, "kept_unbound": "something-else"}) {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    assert_eq!(
        take_kept_unbound(&mut read, HTTP_DRAFT_FIELD),
        Some(KeptUnbound::OtherFolder)
    );
}

#[test]
fn test_a_bare_request_document_keeps_a_field_of_the_markers_name() {
    let mut read = match json!({"id": "request", "kept_unbound": "history"}) {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    assert_eq!(take_kept_unbound(&mut read, HTTP_DRAFT_FIELD), None);
    assert!(read.contains_key("kept_unbound"));
}

#[gpui::test]
fn test_connect_then_without_an_offer_runs_nothing(cx: &mut TestAppContext) {
    let followed = Rc::new(Cell::new(false));
    let window = cx.add_empty_window();
    let ran = window.update(|window, cx| {
        let followed = Rc::clone(&followed);
        WorkspaceConnect::None.connect_then(window, cx, move |_window, _cx| followed.set(true))
    });
    window.run_until_parked();
    assert!(!ran);
    assert!(
        !followed.get(),
        "nothing follows a connection never offered"
    );
}

#[test]
fn test_the_confirm_names_the_host_the_send_parses_not_a_text_split() {
    // `\` is a path separator for http(s) under WHATWG rules: the request goes to
    // `evil.example`, so the dialog must say so, never `good.example`.
    assert_eq!(
        super::destination_of("https://evil.example\\@good.example/x"),
        "evil.example"
    );
    assert_eq!(
        super::destination_of("https://user:pass@api.example:8443/v1"),
        "api.example:8443"
    );
    assert_eq!(
        super::destination_of("https://{{base_url}}/v1"),
        "the host {{base_url}} resolves to"
    );
    assert_eq!(
        super::destination_of("not a url"),
        "no host yet (the URL is not valid)"
    );
}
