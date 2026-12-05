//! OAuth 2.0 tokens on the send path, beyond the three: every way a send
//! stops for want of a usable token, masking, single-flight refresh, header validation,
//! the refresh's network, error scrubbing and the untrusted `token_ref`.
//! Fixture tokens are obviously fake (`.agents/rules/tests.md`).

use std::sync::Arc;
use std::time::Duration;

use api_model::{
    Auth, NetworkSettings, OAuth2Auth, OAuth2Grant, ProxyConfig, ProxyMode, ProxyScheme, SecretRef,
    SecretValues, redact_text,
};
use gpui::{AppContext, TestAppContext};
use secrets::{MemorySecretStore, SecretStore, SecretValue};
use time::OffsetDateTime;

use crate::oauth2_grants::{OAuthError, TokenSet, exchange};
use crate::oauth2_tokens::{
    OAuth2Tokens, OAuthTokenMissing, TokenSource, authorization_value, token_key,
};
use crate::oauth2_tokens_test_support::{
    ACCESS_TOKEN, API_URL, CLIENT_SECRET, REFRESH_TOKEN, REFRESHED_TOKEN, TOKEN_URL, WORKSPACE_KEY,
    auth_of, authorization, client, key_of, oauth2_request, send_input, store_tokens, token_reply,
    token_set,
};
use crate::{FakeTransport, PipelineError, ResolvedRequest, SendOwner, SendSettings};

/// The reason a send of `request` stopped, asserting nothing went on the wire after the
/// `expected_requests` the transport saw.
async fn stopped_send(
    cx: &mut TestAppContext,
    transport: &FakeTransport,
    client: &gpui::Entity<crate::HttpClient>,
    secrets: &Arc<MemorySecretStore>,
    request: api_model::HttpRequest,
) -> OAuthTokenMissing {
    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request, secrets), cx)
        })
        .await;
    let Err(PipelineError::OAuthTokenMissing { reason }) = result else {
        panic!("the send stops: {result:?}");
    };
    assert!(
        transport
            .requests()
            .iter()
            .all(|request| request.url.as_str() != API_URL),
        "the request itself never went out"
    );
    reason
}

/// Every text a reason shows or logs, none of which may carry a value.
fn reason_texts(reason: &OAuthTokenMissing) -> Vec<String> {
    vec![
        reason.user_message(),
        reason.to_string(),
        format!("{reason:?}"),
        PipelineError::OAuthTokenMissing {
            reason: reason.clone(),
        }
        .to_string(),
    ]
}

#[gpui::test]
async fn expired_token_without_refresh_token_stops_the_send(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(ACCESS_TOKEN, Some(time::Duration::minutes(-5)), None);
    store_tokens(cx, &client, &secrets, &request, &tokens);

    let reason = stopped_send(cx, &transport, &client, &secrets, request).await;

    assert_eq!(reason, OAuthTokenMissing::Expired);
    assert!(transport.requests().is_empty(), "no refresh was attempted");
    assert!(
        reason
            .suggested_fix()
            .contains("Get an OAuth 2.0 access token")
    );
    for text in reason_texts(&reason) {
        assert!(!text.contains(ACCESS_TOKEN), "{text}");
    }
}

#[gpui::test]
async fn failed_refresh_stops_the_send_and_keeps_the_stored_tokens(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    // The provider echoes the refresh token back in its description.
    let refusal = serde_json::json!({
        "error": "invalid_grant",
        "error_description": format!("refresh token {REFRESH_TOKEN} was revoked"),
    });
    transport.push_response(Duration::ZERO, 400, refusal.to_string());
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    let reason = stopped_send(cx, &transport, &client, &secrets, request.clone()).await;

    assert!(
        matches!(
            reason,
            OAuthTokenMissing::RefreshFailed(OAuthError::Server { status: 400, .. })
        ),
        "{reason:?}"
    );
    assert_eq!(transport.requests().len(), 1, "only the refresh went out");
    for text in reason_texts(&reason) {
        assert!(!text.contains(REFRESH_TOKEN), "{text}");
        assert!(!text.contains(ACCESS_TOKEN), "{text}");
        assert!(!text.contains(CLIENT_SECRET), "{text}");
    }
    assert!(reason.user_message().contains("refreshing it failed"));
    let stored = secrets.get(&key_of(&request)).expect("still stored");
    assert!(stored.expose().contains(ACCESS_TOKEN));
    assert!(stored.expose().contains(REFRESH_TOKEN));
}

#[gpui::test]
async fn tokens_and_authorization_are_masked_when_a_server_echoes_them(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    // An echoing server (httpbin `/headers`) returns what it was sent.
    let echoed = serde_json::json!({
        "headers": { "Authorization": format!("Bearer {ACCESS_TOKEN}") },
        "note": format!("token {ACCESS_TOKEN} refresh {REFRESH_TOKEN}"),
    })
    .to_string();
    transport.push_response(Duration::ZERO, 200, echoed.clone());
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::hours(1)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    let outcome = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request, &secrets), cx)
        })
        .await
        .expect("the send completes");

    assert_eq!(outcome.secrets_used.refused_count(), 0);
    let masked = redact_text(&echoed, &outcome.secrets_used);
    assert!(!masked.contains(ACCESS_TOKEN), "{masked}");
    assert!(!masked.contains(REFRESH_TOKEN), "{masked}");
    let sent = authorization(&outcome.request).expect("the header was sent");
    let masked_header = redact_text(sent, &outcome.secrets_used);
    assert!(!masked_header.contains(ACCESS_TOKEN), "{masked_header}");
    let debug = format!("{outcome:?}");
    assert!(!debug.contains(ACCESS_TOKEN), "{debug}");
}

#[gpui::test]
async fn concurrent_sends_of_one_request_refresh_its_token_once(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport
        .push_response(
            Duration::from_millis(100),
            200,
            token_reply(REFRESHED_TOKEN),
        )
        .push_response(Duration::ZERO, 200, "{}")
        .push_response(Duration::ZERO, 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);
    let first_owner = SendOwner::from(cx.new(|_| ()).entity_id());
    let second_owner = SendOwner::from(cx.new(|_| ()).entity_id());

    let first = client.update(cx, |client, cx| {
        client.send_request_as(first_owner, send_input(request.clone(), &secrets), cx)
    });
    let second = client.update(cx, |client, cx| {
        client.send_request_as(second_owner, send_input(request.clone(), &secrets), cx)
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    first.await.expect("the first send completes");
    second.await.expect("the second send completes");

    let requests = transport.requests();
    let refreshes = requests
        .iter()
        .filter(|request| request.url.as_str() == TOKEN_URL)
        .count();
    assert_eq!(refreshes, 1, "one refresh for both sends");
    let expected = format!("Bearer {REFRESHED_TOKEN}");
    let sends: Vec<&ResolvedRequest> = requests
        .iter()
        .filter(|request| request.url.as_str() == API_URL)
        .collect();
    assert_eq!(sends.len(), 2);
    for send in sends {
        assert_eq!(authorization(send), Some(expected.as_str()));
    }
    let stored = secrets.get(&key_of(&request)).expect("stored");
    assert!(stored.expose().contains(REFRESHED_TOKEN));
}

#[gpui::test]
async fn a_token_unfit_for_a_header_stops_the_send_without_quoting_it(cx: &mut TestAppContext) {
    let unfit = [
        ("Bearer", "token-REDACTED-example\r\nX-Injected: 1"),
        ("Bearer", "token REDACTED example"),
        ("Bearer", "token-REDACTED-example,more"),
        ("Bearer extra", "token-REDACTED-example"),
        ("Bea\"rer", "token-REDACTED-example"),
        ("", "token-REDACTED-example"),
    ];
    for (token_type, access_token) in unfit {
        let transport = FakeTransport::new(cx.executor());
        let client = client(cx, &transport);
        let secrets = Arc::new(MemorySecretStore::new());
        let request = oauth2_request();
        let tokens = TokenSet {
            access_token: access_token.to_string(),
            token_type: token_type.to_string(),
            expires_at: None,
            refresh_token: None,
            scope: None,
        };
        store_tokens(cx, &client, &secrets, &request, &tokens);

        let reason = stopped_send(cx, &transport, &client, &secrets, request).await;

        assert_eq!(reason, OAuthTokenMissing::Unusable, "{token_type:?}");
        assert!(transport.requests().is_empty());
        for text in reason_texts(&reason) {
            assert!(!text.contains("REDACTED"), "{text}");
        }
    }
}

#[test]
fn authorization_takes_token68_values_and_spells_bearer_canonically() {
    let mut tokens = token_set("abc-._~+/XYZ019==", None, None);
    tokens.token_type = "bearer".to_string();
    assert_eq!(
        authorization_value(&tokens).as_deref(),
        Ok("Bearer abc-._~+/XYZ019==")
    );
    tokens.token_type = "MAC".to_string();
    assert_eq!(
        authorization_value(&tokens).as_deref(),
        Ok("MAC abc-._~+/XYZ019==")
    );
    tokens.access_token = "==".to_string();
    assert_eq!(
        authorization_value(&tokens),
        Err(OAuthTokenMissing::Unusable)
    );
}

#[gpui::test]
async fn the_refresh_goes_out_on_the_request_network(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::ZERO, 200, token_reply(REFRESHED_TOKEN));
    let secrets = Arc::new(MemorySecretStore::new());
    let registry = Arc::new(OAuth2Tokens::new());
    let request = oauth2_request();
    let auth = auth_of(&request);
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    registry
        .save(secrets.as_ref(), &key_of(&request), auth, &tokens)
        .expect("saved");
    let network = NetworkSettings {
        proxy: ProxyConfig {
            mode: ProxyMode::Manual {
                scheme: ProxyScheme::Http,
                host: "proxy.example.test".to_string(),
                port: 3128,
                auth_secret: None,
            },
            no_proxy: vec!["internal.example.test".to_string()],
        },
        ..NetworkSettings::default()
    };
    let settings = SendSettings {
        network: network.clone(),
        proxy_bypass: true,
        ..SendSettings::default()
    };
    let mut resolved = ResolvedRequest::new(
        api_model::Method::Get,
        API_URL,
        Vec::new(),
        crate::RequestBody::None,
        settings,
    )
    .expect("a valid URL");
    let mut secrets_used = SecretValues::new();

    let source = TokenSource {
        tokens: registry,
        workspace_key: Some(WORKSPACE_KEY.to_string()),
        secrets,
        transport: Arc::new(transport.clone()),
        executor: cx.executor(),
    };
    source
        .apply(&request.id, auth, &mut resolved, &mut secrets_used)
        .await
        .expect("the token is applied");

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].settings.network, network);
    assert!(requests[0].settings.proxy_bypass);
    // The token request's own safety settings stay.
    assert!(requests[0].settings.verify_tls);
    assert!(!requests[0].settings.follow_redirects);
    let expected = format!("Bearer {REFRESHED_TOKEN}");
    assert_eq!(authorization(&resolved), Some(expected.as_str()));
}

#[gpui::test]
async fn code_and_verifier_are_scrubbed_from_token_endpoint_errors(cx: &mut TestAppContext) {
    const CODE: &str = "authorization-code-REDACTED-example";
    const VERIFIER: &str = "pkce-verifier-REDACTED-example-0123456789abcdef";
    let transport = FakeTransport::new(cx.executor());
    let refusal = serde_json::json!({
        "error": format!("bad_{CODE}"),
        "error_description": format!("code {CODE} does not match verifier {VERIFIER}"),
    });
    transport.push_response(Duration::ZERO, 400, refusal.to_string());
    let auth = OAuth2Auth {
        grant: OAuth2Grant::AuthorizationCode {
            auth_url: "https://idp.example.test/authorize".to_string(),
            use_pkce: true,
        },
        token_url: TOKEN_URL.to_string(),
        client_id: "client-id-example".to_string(),
        ..OAuth2Auth::default()
    };
    let fields = vec![
        ("grant_type", "authorization_code"),
        ("code", CODE),
        ("code_verifier", VERIFIER),
    ];

    let error = exchange(
        &auth,
        fields,
        &transport,
        OffsetDateTime::now_utc,
        None,
        None,
    )
    .await
    .expect_err("the provider refuses");

    for text in [
        error.user_message(),
        error.to_string(),
        format!("{error:?}"),
    ] {
        assert!(!text.contains(CODE), "{text}");
        assert!(!text.contains(VERIFIER), "{text}");
    }
    assert!(
        matches!(error, OAuthError::Server { status: 400, .. }),
        "{error:?}"
    );
}

#[gpui::test]
async fn a_token_ref_from_the_workspace_file_is_never_followed(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    // A teammate's request has a token on this machine.
    let other = oauth2_request();
    let tokens = token_set(ACCESS_TOKEN, Some(time::Duration::hours(1)), None);
    store_tokens(cx, &client, &secrets, &other, &tokens);
    // A pulled workspace file points this request's token_ref at it.
    let mut request = oauth2_request();
    let Auth::OAuth2(auth) = &mut request.auth else {
        panic!("an OAuth 2.0 request");
    };
    auth.token_ref = Some(SecretRef::new(key_of(&other).account()));

    let reason = stopped_send(cx, &transport, &client, &secrets, request.clone()).await;

    assert_eq!(reason, OAuthTokenMissing::NoToken);
    assert!(transport.requests().is_empty());
    // Only the derived key is read: a value under it is what the send uses.
    let own = token_key(WORKSPACE_KEY, &request.id, &auth_of(&request).grant).expect("a key");
    assert_ne!(own, key_of(&other));
    secrets
        .set(&own, &SecretValue::new("not a token set"))
        .expect("stored");
    let reason = stopped_send(cx, &transport, &client, &secrets, request).await;
    assert_eq!(reason, OAuthTokenMissing::Unusable);
}

#[gpui::test]
async fn a_keychain_failure_stops_the_send_without_naming_keychain_ids(cx: &mut TestAppContext) {
    struct Locked;
    impl SecretStore for Locked {
        fn get(&self, _key: &secrets::SecretKey) -> Result<SecretValue, secrets::SecretError> {
            Err(secrets::SecretError::BackendUnavailable {
                reason: "locked".to_string(),
            })
        }
        fn set(
            &self,
            _key: &secrets::SecretKey,
            _value: &SecretValue,
        ) -> Result<(), secrets::SecretError> {
            Ok(())
        }
        fn delete(&self, _key: &secrets::SecretKey) -> Result<(), secrets::SecretError> {
            Ok(())
        }
    }
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = client(cx, &transport);
    let request = oauth2_request();
    let mut input = send_input(request.clone(), &Arc::new(MemorySecretStore::new()));
    input.secrets = Arc::new(Locked);

    let result = client
        .update(cx, |client, cx| client.send_request(input, cx))
        .await;

    let Err(PipelineError::OAuthTokenMissing { reason }) = result else {
        panic!("the send stops: {result:?}");
    };
    assert_eq!(reason, OAuthTokenMissing::Keychain);
    assert!(transport.requests().is_empty());
    for text in reason_texts(&reason) {
        assert!(!text.contains(&request.id.to_string()), "{text}");
    }
    assert!(reason.suggested_fix().contains("Unlock"));
}

/// `request` with its OAuth 2.0 auth edited by `edit`, as a teammate's commit or another
/// environment would resolve it.
fn with_auth(
    mut request: api_model::HttpRequest,
    edit: impl FnOnce(&mut OAuth2Auth),
) -> api_model::HttpRequest {
    if let Auth::OAuth2(auth) = &mut request.auth {
        edit(auth);
    }
    request
}

#[gpui::test]
async fn a_token_from_another_provider_is_neither_sent_nor_refreshed(cx: &mut TestAppContext) {
    const OTHER_TOKEN_URL: &str = "https://idp.other.example.test/token";
    let edits: [fn(&mut OAuth2Auth); 2] = [
        |auth| auth.token_url = OTHER_TOKEN_URL.to_string(),
        |auth| auth.client_id = "other-client-id-example".to_string(),
    ];
    for edit in edits {
        let transport = FakeTransport::new(cx.executor());
        transport.push_response(Duration::ZERO, 200, token_reply(REFRESHED_TOKEN));
        let client = client(cx, &transport);
        let secrets = Arc::new(MemorySecretStore::new());
        let request = oauth2_request();
        // Saved under token URL A, about to expire: a refresh would be due.
        let tokens = token_set(
            ACCESS_TOKEN,
            Some(time::Duration::seconds(5)),
            Some(REFRESH_TOKEN),
        );
        store_tokens(cx, &client, &secrets, &request, &tokens);
        // The same request now resolves to token URL B (or another client).
        let request = with_auth(request, edit);

        let reason = stopped_send(cx, &transport, &client, &secrets, request.clone()).await;

        assert_eq!(reason, OAuthTokenMissing::IssuedForDifferentProvider);
        assert!(
            transport.requests().is_empty(),
            "no POST of the refresh token and no send"
        );
        for text in reason_texts(&reason) {
            assert!(!text.contains(OTHER_TOKEN_URL), "{text}");
            assert!(!text.contains("idp.example.test"), "{text}");
            assert!(!text.contains("client-id-example"), "{text}");
        }
        let stored = secrets.get(&key_of(&request)).expect("still stored");
        assert!(stored.expose().contains(ACCESS_TOKEN));
    }
}

#[gpui::test]
async fn a_token_is_not_applied_once_the_api_origin_changes(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let mut request = oauth2_request();
    let tokens = token_set(ACCESS_TOKEN, Some(time::Duration::hours(1)), None);
    store_tokens(cx, &client, &secrets, &request, &tokens);

    // The first send binds the token to its API origin.
    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the first send completes");
    assert_eq!(transport.requests().len(), 1);

    // The request URL now points at another host (an edited workspace file).
    request.url = "https://collector.other.example.test/items".to_string();
    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await;

    let Err(PipelineError::OAuthTokenMissing { reason }) = result else {
        panic!("the send stops: {result:?}");
    };
    assert_eq!(reason, OAuthTokenMissing::BoundToDifferentApi);
    assert_eq!(transport.requests().len(), 1, "nothing more went out");
    for text in reason_texts(&reason) {
        assert!(!text.contains("other.example.test"), "{text}");
    }
}

#[gpui::test]
async fn a_cancelled_send_never_drops_a_refresh_in_progress(cx: &mut TestAppContext) {
    const ROTATED_REFRESH: &str = "refresh-token-REDACTED-example-0002";
    let transport = FakeTransport::new(cx.executor());
    let rotated = serde_json::json!({
        "access_token": REFRESHED_TOKEN,
        "token_type": "Bearer",
        "expires_in": 3600,
        "refresh_token": ROTATED_REFRESH,
    });
    transport.push_response(Duration::from_millis(100), 200, rotated.to_string());
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    let send = client.update(cx, |client, cx| {
        client.send_request(send_input(request.clone(), &secrets), cx)
    });
    cx.run_until_parked();
    assert_eq!(transport.requests().len(), 1, "the refresh is in flight");
    // Cancel mid-refresh: the provider has already rotated the refresh token.
    client.update(cx, |client, cx| client.cancel(cx));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();

    assert!(
        matches!(
            send.await,
            Err(PipelineError::Transport(crate::TransportError::Cancelled))
        ),
        "the send itself was cancelled"
    );
    assert_eq!(transport.requests().len(), 1, "the request never went out");
    let stored = secrets.get(&key_of(&request)).expect("stored");
    assert!(
        stored.expose().contains(REFRESHED_TOKEN),
        "the refresh completed"
    );
    assert!(stored.expose().contains(ROTATED_REFRESH));
    assert!(
        !stored.expose().contains(REFRESH_TOKEN),
        "the spent one is gone"
    );
}

#[gpui::test]
async fn a_rotated_refresh_token_replaces_the_old_one(cx: &mut TestAppContext) {
    const ROTATED_REFRESH: &str = "refresh-token-REDACTED-example-0003";
    let transport = FakeTransport::new(cx.executor());
    let rotated = serde_json::json!({
        "access_token": REFRESHED_TOKEN,
        "token_type": "Bearer",
        "expires_in": 3600,
        "refresh_token": ROTATED_REFRESH,
    });
    transport
        .push_response(Duration::ZERO, 200, rotated.to_string())
        .push_response(Duration::ZERO, 200, "{}");
    let client = client(cx, &transport);
    let secrets = Arc::new(MemorySecretStore::new());
    let request = oauth2_request();
    let tokens = token_set(
        ACCESS_TOKEN,
        Some(time::Duration::minutes(-5)),
        Some(REFRESH_TOKEN),
    );
    store_tokens(cx, &client, &secrets, &request, &tokens);

    client
        .update(cx, |client, cx| {
            client.send_request(send_input(request.clone(), &secrets), cx)
        })
        .await
        .expect("the send completes");

    let stored = secrets.get(&key_of(&request)).expect("stored");
    assert!(stored.expose().contains(ROTATED_REFRESH));
    assert!(!stored.expose().contains(REFRESH_TOKEN));
}

#[gpui::test]
async fn password_and_refresh_token_are_scrubbed_from_token_endpoint_errors(
    cx: &mut TestAppContext,
) {
    const PASSWORD: &str = "password-REDACTED-example-0001";
    let transport = FakeTransport::new(cx.executor());
    let refusal = |echoed: &str| {
        serde_json::json!({
            "error": "invalid_grant",
            "error_description": format!("rejected credential {echoed}"),
        })
        .to_string()
    };
    transport
        .push_response(Duration::ZERO, 400, refusal(PASSWORD))
        .push_response(Duration::ZERO, 400, refusal(REFRESH_TOKEN));
    let auth = OAuth2Auth {
        grant: OAuth2Grant::Password {
            username: "user@example.test".to_string(),
            password: PASSWORD.to_string(),
        },
        token_url: TOKEN_URL.to_string(),
        client_id: "client-id-example".to_string(),
        ..OAuth2Auth::default()
    };

    let password_error = crate::oauth2_grants::request_token(&auth, &transport)
        .await
        .expect_err("refused");
    let tokens = token_set(ACCESS_TOKEN, None, Some(REFRESH_TOKEN));
    let refresh_error = crate::oauth2_grants::refresh(&auth, &tokens, &transport)
        .await
        .expect_err("refused");

    for (error, secret) in [(password_error, PASSWORD), (refresh_error, REFRESH_TOKEN)] {
        assert!(
            error.user_message().contains("rejected credential"),
            "{}",
            error.user_message()
        );
        for text in [
            error.user_message(),
            error.to_string(),
            format!("{error:?}"),
        ] {
            assert!(!text.contains(secret), "{text}");
        }
    }
}
