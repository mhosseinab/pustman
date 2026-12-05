//! The authorization-code exchange on the app's network: "Get new access
//! token" never posts the code around a configured proxy. Fixture credentials are
//! obviously fake (`.agents/rules/tests.md`).

use std::sync::{Arc, Mutex, PoisonError};

use api_model::{NetworkSettings, ProxyConfig, ProxyMode, ProxyScheme};
use futures::future::BoxFuture;

use super::oauth2_pkce_test_support::{
    BrowserRequest, CODE, FakeBrowser, authorization_code, callback, query,
};
use super::{AuthorizeOptions, authorize_on_network};
use crate::oauth2_grants::TokenNetwork;
use crate::oauth2_grants::oauth2_test_support::{ACCESS_TOKEN, fixed_now};
use crate::response::{Response, ResponseBody};
use crate::{ResolvedRequest, Transport, TransportError};

/// A token endpoint that records every request and answers each with a token.
#[derive(Clone, Default)]
struct RecordingIdp {
    requests: Arc<Mutex<Vec<ResolvedRequest>>>,
}

impl Transport for RecordingIdp {
    fn send(
        &self,
        request: ResolvedRequest,
    ) -> BoxFuture<'static, Result<Response, TransportError>> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let body = format!(
            r#"{{"access_token":"{ACCESS_TOKEN}","token_type":"Bearer","expires_in":3600}}"#
        );
        Box::pin(async move { Ok(Response::new(200, "OK", ResponseBody::Bytes(body.into()))) })
    }
}

fn app_network() -> NetworkSettings {
    NetworkSettings {
        proxy: ProxyConfig {
            mode: ProxyMode::Manual {
                scheme: ProxyScheme::Http,
                host: "proxy.example.test".to_string(),
                port: 3128,
                auth_secret: None,
            },
            no_proxy: Vec::new(),
        },
        ..NetworkSettings::default()
    }
}

#[tokio::test]
async fn test_code_exchange_goes_out_on_the_given_network() {
    let idp = RecordingIdp::default();
    let auth = authorization_code(
        "https://idp.example.test/authorize",
        "https://idp.example.test/token",
    );
    let network = TokenNetwork {
        network: app_network(),
        proxy_bypass: false,
    };
    let browser = FakeBrowser::default();

    let tokens = authorize_on_network(
        &auth,
        &idp,
        &network,
        &tokio::runtime::Handle::current(),
        browser.opener(|url| {
            let state = query(url, "state").unwrap_or_default();
            BrowserRequest::get(callback(url, &[("code", CODE), ("state", &state)]))
        }),
        AuthorizeOptions::default(),
        fixed_now,
    )
    .await
    .expect("a token");

    assert_eq!(tokens.access_token, ACCESS_TOKEN);
    let requests = idp
        .requests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(requests.len(), 1, "one code exchange");
    assert_eq!(requests[0].settings.network, app_network());
    assert!(!requests[0].settings.proxy_bypass);
}
