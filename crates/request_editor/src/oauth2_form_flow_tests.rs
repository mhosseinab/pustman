//! The OAuth 2.0 form beyond the four: Cancel stops a token request, a
//! window with no workspace key says so instead of saving a token no send could find
//!, and the client secret starts masked behind its reveal toggle.

use std::time::Duration;

use gpui::TestAppContext;
use http_engine::FakeTransport;
use ui::test_support::draw_window;

use crate::oauth2_form::OAuth2FieldId;
use crate::oauth2_form::tests::{
    CLIENT_SECRET, WORKSPACE_KEY, client_credentials, get_new_token, open_editor, status,
    token_reply,
};

#[gpui::test]
fn test_cancel_drops_the_token_request_and_stores_nothing(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(30), 200, token_reply());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);

    tab.update(cx, |tab, cx| tab.request_oauth2_token(cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(cx.read(|cx| tab.read(cx).oauth2.is_obtaining()));
    assert!(
        cx.debug_bounds(crate::oauth2_form::OAUTH2_PROGRESS_SELECTOR)
            .is_some(),
        "progress shows while it waits"
    );

    tab.update(cx, |tab, cx| tab.cancel_oauth2_token(cx));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    draw_window(cx);

    assert!(!cx.read(|cx| tab.read(cx).oauth2.is_obtaining()));
    assert_eq!(transport.dropped(), 1, "the token request was dropped");
    assert_eq!(status(&tab, cx), "No token");
}

#[gpui::test]
fn test_no_workspace_key_is_explained_and_requests_nothing(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply());
    let opened = open_editor(cx, &transport, client_credentials(), None);
    let (tab, cx) = (opened.tab, opened.cx);

    get_new_token(&tab, cx);

    let error = cx
        .read(|cx| tab.read(cx).oauth2.error())
        .expect("the failure shows");
    assert!(error.contains("no workspace key"), "{error}");
    assert!(transport.requests().is_empty(), "no token request went out");
}

#[gpui::test]
fn test_client_secret_starts_masked_with_a_reveal(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);

    let (masked, value, shown) = cx.read(|cx| {
        let input = tab
            .read(cx)
            .oauth2
            .input(OAuth2FieldId::ClientSecret)
            .read(cx);
        (
            input.is_masked(),
            input.text(),
            input.display_text().to_string(),
        )
    });
    assert!(masked, "the client secret is masked by default");
    assert_eq!(value, CLIENT_SECRET, "masking is display-deep");
    assert!(!shown.contains(CLIENT_SECRET), "masked: {shown}");
    assert!(cx.debug_bounds("auth-reveal-client-secret").is_some());
}
