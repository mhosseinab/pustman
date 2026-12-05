//! The Auth tab's OAuth 1.0 form, driven the way a user drives it: the type
//! picker lists it, the secrets are masked, Tab walks the rows in order, and a send of
//! what the form built is signed so that a loopback server verifying the signature
//! accepts it. Fixture credentials are obviously fake (`.agents/rules/tests.md`).

use std::collections::BTreeMap;

use api_model::{Auth, HttpRequest, Method, OAuth1Auth, OAuth1Placement, OAuth1SignatureMethod};
use gpui::{Entity, FocusHandle, Focusable, Modifiers, TestAppContext, VisualTestContext};
use http_engine::oauth1::{self, Freshness};
use http_engine::{
    AppliedAuth, RequestBody, ReqwestTransport, ResolvedRequest, SendSettings, TestServer,
    Transport, apply_auth,
};
use text_input::TextInput;
use ui::test_support::{draw_window, init_test};

use super::OAuth1FieldId;
use crate::RequestEditor;
use crate::auth_tab::{AuthTab, AuthType};

const CONSUMER_KEY: &str = "consumer-key-example";
const CONSUMER_SECRET: &str = "consumer-secret-REDACTED-example";
const TOKEN: &str = "token-REDACTED-example";
const TOKEN_SECRET: &str = "token-secret-REDACTED-example";

fn open_editor(
    cx: &mut TestAppContext,
    auth: Auth,
) -> (
    Entity<RequestEditor>,
    Entity<AuthTab>,
    &mut VisualTestContext,
) {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = "https://api.example.com/v1/statuses".to_string();
    request.auth = auth;
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let strip_tab = cx
        .debug_bounds("request-tab-auth")
        .expect("the Auth tab is in the request tab strip");
    cx.simulate_click(strip_tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let auth_tab = cx.read(|cx| editor.read(cx).auth_tab().clone());
    (editor, auth_tab, cx)
}

fn input_of(
    tab: &Entity<AuthTab>,
    field: OAuth1FieldId,
    cx: &VisualTestContext,
) -> Entity<TextInput> {
    cx.read(|cx| tab.read(cx).oauth1.input(field).clone())
}

fn type_into(tab: &Entity<AuthTab>, field: OAuth1FieldId, cx: &mut VisualTestContext, text: &str) {
    let input = input_of(tab, field, cx);
    cx.update(|window, cx| {
        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
    });
    draw_window(cx);
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

fn draft_auth(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Auth {
    cx.read(|cx| editor.read(cx).draft().auth.clone())
}

#[gpui::test]
fn test_oauth1_appears_in_auth_kind_list(cx: &mut TestAppContext) {
    assert!(AuthType::PICKER_TYPES.contains(&AuthType::OAuth1));
    assert_eq!(AuthType::OAuth1.label(), "OAuth 1.0");

    let (editor, tab, cx) = open_editor(cx, Auth::None);
    tab.update(cx, |tab, cx| tab.set_auth_type(AuthType::OAuth1, cx));
    cx.run_until_parked();
    draw_window(cx);

    for key in [
        "signature",
        "consumer-key",
        "consumer-secret",
        "access-token",
        "token-secret",
        "oauth1-realm",
        "add-to",
        "signed-with",
    ] {
        assert!(
            cx.debug_bounds(Box::leak(format!("auth-label-{key}").into_boxed_str()))
                .is_some(),
            "the OAuth 1.0 form shows its {key} row"
        );
    }
    assert!(cx.debug_bounds("auth-oauth1-note").is_some());
    let Auth::OAuth1(auth) = draft_auth(&editor, cx) else {
        panic!("picking OAuth 1.0 hands the draft an OAuth 1.0 auth");
    };
    assert_eq!(auth.signature_method, "HMAC-SHA1");
    assert_eq!(auth.add_to, OAuth1Placement::Header);

    tab.update(cx, |tab, cx| {
        tab.set_oauth1_signature_method(OAuth1SignatureMethod::Plaintext, cx);
        tab.set_oauth1_add_to(OAuth1Placement::Body, cx);
    });
    cx.run_until_parked();
    let Auth::OAuth1(auth) = draft_auth(&editor, cx) else {
        panic!("the draft keeps the OAuth 1.0 auth");
    };
    assert_eq!(auth.signature_method, "PLAINTEXT");
    assert_eq!(auth.add_to, OAuth1Placement::Body);
}

#[gpui::test]
fn test_secret_fields_are_masked(cx: &mut TestAppContext) {
    let auth = OAuth1Auth {
        consumer_key: CONSUMER_KEY.to_string(),
        consumer_secret: CONSUMER_SECRET.to_string(),
        token: TOKEN.to_string(),
        token_secret: TOKEN_SECRET.to_string(),
        ..OAuth1Auth::default()
    };
    let (_editor, tab, cx) = open_editor(cx, Auth::OAuth1(auth));
    assert_eq!(cx.read(|cx| tab.read(cx).auth_type()), AuthType::OAuth1);

    for id in OAuth1FieldId::ALL {
        let input = input_of(&tab, id, cx);
        let (masked, display) =
            cx.read(|cx| input.read_with(cx, |input, _| (input.is_masked(), input.display_text())));
        assert_eq!(masked, id.is_secret(), "{id:?} is masked iff a secret");
        if id.is_secret() {
            assert!(
                !display.contains("REDACTED"),
                "{id:?} never shows its value"
            );
        }
    }
    for key in ["consumer-secret", "token-secret"] {
        assert!(
            cx.debug_bounds(Box::leak(
                format!("auth-use-variable-{key}").into_boxed_str()
            ))
            .is_some(),
            "the {key} row wears \"Use variable\""
        );
    }
    assert!(
        !cx.read(|cx| tab.read(cx).shows_secret_hint()),
        "opening a request is not an edit: no nudge yet"
    );
    type_into(&tab, OAuth1FieldId::TokenSecret, cx, "x");
    assert!(
        cx.read(|cx| tab.read(cx).shows_secret_hint()),
        "a typed-in OAuth 1.0 secret raises the literal-secret nudge"
    );
}

#[gpui::test]
fn test_fields_are_keyboard_reachable_in_order(cx: &mut TestAppContext) {
    let (_editor, tab, cx) = open_editor(cx, Auth::OAuth1(OAuth1Auth::default()));
    draw_window(cx);
    let mut expected: Vec<FocusHandle> =
        vec![cx.read(|cx| tab.read(cx).oauth1.signature_focus().clone())];
    for id in OAuth1FieldId::ALL {
        let input = input_of(&tab, id, cx);
        expected.push(cx.read(|cx| input.read(cx).focus_handle(cx)));
    }
    expected.push(cx.read(|cx| tab.read(cx).oauth1.add_to_focus().clone()));

    let first = expected[0].clone();
    cx.update(|window, cx| window.focus(&first, cx));
    draw_window(cx);
    let mut reached = vec![0usize];
    let mut next = 1;
    for _ in 0..40 {
        if next == expected.len() {
            break;
        }
        cx.update(|window, cx| window.focus_next(cx));
        draw_window(cx);
        let focused =
            cx.update(|window, _cx| expected.iter().position(|handle| handle.is_focused(window)));
        if let Some(index) = focused {
            assert!(
                index >= next,
                "Tab went back to row {index} after row {}",
                next - 1
            );
            reached.push(index);
            next = index + 1;
        }
    }
    assert_eq!(
        reached,
        (0..expected.len()).collect::<Vec<_>>(),
        "Tab reaches Signature, every field and Add to, in row order"
    );
}

#[gpui::test]
fn test_send_signs_and_verifier_server_accepts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (editor, tab, cx) = open_editor(cx, Auth::None);
    tab.update(cx, |tab, cx| tab.set_auth_type(AuthType::OAuth1, cx));
    cx.run_until_parked();
    draw_window(cx);
    type_into(&tab, OAuth1FieldId::ConsumerKey, cx, CONSUMER_KEY);
    type_into(&tab, OAuth1FieldId::ConsumerSecret, cx, CONSUMER_SECRET);
    type_into(&tab, OAuth1FieldId::Token, cx, TOKEN);
    type_into(&tab, OAuth1FieldId::TokenSecret, cx, TOKEN_SECRET);
    let auth = draft_auth(&editor, cx);
    let Auth::OAuth1(oauth1_auth) = auth.clone() else {
        panic!("the form built an OAuth 1.0 auth");
    };
    assert_eq!(oauth1_auth.consumer_secret, CONSUMER_SECRET);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a tokio runtime");
    let server = runtime
        .block_on(TestServer::start())
        .expect("the loopback server starts");
    let url = server.url().join("statuses?count=2").expect("a URL");
    let mut request = ResolvedRequest::new(
        Method::Get,
        url.as_str(),
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid URL");
    let applied = apply_auth(&mut request, &auth, &[], str::to_string);
    assert_eq!(applied, AppliedAuth::Applied);

    let transport = ReqwestTransport::new(runtime.handle().clone());
    let response = runtime
        .block_on(transport.send(request))
        .expect("the send reaches the server");
    assert_eq!(response.status, 200);

    let received = server.requests();
    let [received] = received.as_slice() else {
        panic!("the server received exactly one request");
    };
    let header = received
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.clone())
        .expect("the request carries an Authorization header");
    let params = header
        .strip_prefix("OAuth ")
        .expect("an OAuth Authorization header");
    let params: BTreeMap<String, String> = params
        .split(", ")
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            let value = value.trim_matches('"');
            // RFC 5849 encodes `+` as `%2B`, so form decoding reads its values exactly.
            let query = format!("v={value}");
            let (_, value) = url::form_urlencoded::parse(query.as_bytes()).next()?;
            Some((name.to_string(), value.into_owned()))
        })
        .collect();
    let signature = params
        .get("oauth_signature")
        .expect("the header carries oauth_signature");
    assert_eq!(params.get("oauth_token").map(String::as_str), Some(TOKEN));

    // The verifier: re-sign what arrived with the server's copy of the secrets and the
    // nonce and timestamp the client sent; a valid request signs to the same value.
    let freshness = Freshness {
        nonce: params.get("oauth_nonce").cloned().expect("a nonce"),
        timestamp: params.get("oauth_timestamp").cloned().expect("a timestamp"),
    };
    let arrived = server
        .url()
        .join(&received.path_and_query)
        .expect("the arrived URL");
    let mut check = ResolvedRequest::new(
        Method::Get,
        arrived.as_str(),
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid URL");
    let expected = oauth1::sign(&oauth1_auth, &mut check, &freshness).expect("the verifier signs");
    assert_eq!(
        &expected.signature, signature,
        "the server's verification accepts the signature"
    );
}
