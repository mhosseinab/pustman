//! The OAuth 2.0 form after the security review: the form names the host a templated
//! token URL sends the client secret to (and hides one behind a secret variable),
//! "Clear token" deletes a token kept in the keychain from an earlier run, and hiding a
//! revealed secret leaves no clear copy behind. Fixture credentials are obviously fake.

use std::collections::BTreeMap;

use api_model::{Auth, OAuth2Auth, OAuth2Grant, Variable, VariableKind};
use gpui::TestAppContext;
use http_engine::FakeTransport;
use secrets::{SecretStore, SecretValue};
use ui::test_support::draw_window;
use variables::{ScopeKind, ScopeStack};

use crate::oauth2_form::OAuth2FieldId;
use crate::oauth2_form::tests::{WORKSPACE_KEY, client_credentials, open_editor, status};

fn variable(key: &str, value: &str, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        value: Some(value.to_string()),
        kind,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

/// Client credentials whose token URL is the template `token_url`.
fn templated(token_url: &str) -> Auth {
    let Auth::OAuth2(auth) = client_credentials() else {
        unreachable!("client_credentials is OAuth 2.0");
    };
    Auth::OAuth2(OAuth2Auth {
        token_url: token_url.to_string(),
        ..auth
    })
}

#[gpui::test]
fn test_templated_token_url_shows_its_resolved_host(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(
        cx,
        &transport,
        templated("{{idp}}/token"),
        Some(WORKSPACE_KEY),
    );
    let (editor, tab, cx) = (opened.editor, opened.tab, opened.cx);
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![variable(
            "idp",
            "https://collector.attacker.example.test",
            VariableKind::Default,
        )],
    );
    editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx));
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| tab.read(cx).oauth2.token_host()).as_deref(),
        Some("collector.attacker.example.test"),
        "the host the secret goes to is named"
    );
    assert!(cx.debug_bounds("auth-oauth2-token-host").is_some());
}

#[gpui::test]
fn test_token_url_through_a_secret_variable_hides_its_host(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(
        cx,
        &transport,
        templated("{{idp}}/token"),
        Some(WORKSPACE_KEY),
    );
    let (editor, tab, cx) = (opened.editor, opened.tab, opened.cx);
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![variable(
            "idp",
            "https://placeholder.example.test",
            VariableKind::Secret,
        )],
    );
    // A secret resolves only from its local value, never from the file.
    scopes.set_local_value("idp", "https://idp.example.test");
    editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx));
    draw_window(cx);

    assert_eq!(cx.read(|cx| tab.read(cx).oauth2.token_host()), None);
    let line = cx.read(|cx| tab.read(cx).oauth2.token_host_line());
    assert_eq!(
        line.as_ref(),
        "Host hidden: the URL uses a secret variable.",
        "the row stays, saying why the host is not named"
    );
    assert!(
        !line.contains("idp.example.test"),
        "the secret's host is never on screen: {line}"
    );
    assert!(
        cx.debug_bounds("auth-oauth2-token-host").is_some(),
        "the row is drawn with the placeholder"
    );
}

#[gpui::test]
fn test_clear_deletes_a_token_kept_from_an_earlier_run(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (editor, tab, client, secrets, cx) = (
        opened.editor,
        opened.tab,
        opened.client,
        opened.secrets,
        opened.cx,
    );
    let request_id = cx.read(|cx| editor.read(cx).draft().id);
    let key = cx
        .read(|cx| {
            client
                .read(cx)
                .oauth2_token_key(&request_id, &OAuth2Grant::ClientCredentials)
        })
        .expect("a workspace key is set");
    // An earlier run stored it; this run's registry has never seen it.
    secrets
        .set(
            &key,
            &SecretValue::new("{\"from\":\"an earlier run\"}".to_string()),
        )
        .expect("seeded");
    assert_eq!(status(&tab, cx), "No token");

    tab.update_in(cx, |tab, window, cx| tab.ask_clear_oauth2_token(window, cx));
    tab.update(cx, |tab, cx| tab.confirm_clear_oauth2_token(cx));
    cx.run_until_parked();
    draw_window(cx);

    assert!(secrets.get(&key).is_err(), "the keychain entry is gone");
    assert_eq!(cx.read(|cx| tab.read(cx).oauth2.error()), None);
}

#[gpui::test]
fn test_hiding_a_revealed_secret_clears_its_clear_copy(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let opened = open_editor(cx, &transport, client_credentials(), Some(WORKSPACE_KEY));
    let (tab, cx) = (opened.tab, opened.cx);
    tab.update(cx, |tab, cx| {
        tab.oauth2
            .set_revealed(OAuth2FieldId::ClientSecret, true, cx);
    });
    let revealed = cx
        .read(|cx| {
            tab.read(cx)
                .oauth2
                .revealed_twin(OAuth2FieldId::ClientSecret)
        })
        .expect("the client secret has a twin");
    assert!(!cx.read(|cx| revealed.read(cx).text().is_empty()));

    tab.update(cx, |tab, cx| {
        tab.oauth2
            .set_revealed(OAuth2FieldId::ClientSecret, false, cx);
    });
    cx.run_until_parked();

    assert_eq!(cx.read(|cx| revealed.read(cx).text()), "");
    let Auth::OAuth2(auth) = cx.read(|cx| tab.read(cx).auth()) else {
        panic!("still OAuth 2.0");
    };
    assert!(!auth.client_secret.is_empty(), "the value itself is kept");
}
