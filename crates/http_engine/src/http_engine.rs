//! `http_engine` — sending a request through a [`Transport`], and the failures the PRD §8.6
//! taxonomy names (PRD §5.1, REQ-HTTP-12).
//!
//! A request reaches the wire as a [`ResolvedRequest`] (PRD §7 resolves `{{variables}}`
//! before this crate sees it) and comes back as a [`Response`] or a [`TransportError`].
//! 4xx and 5xx are responses, not errors: they render normally (§8.6).
//! [`HttpClient::send_request`] takes the unresolved request instead and runs [`prepare`]
//! first: the secrets it references are read from the keychain and an unset one fails the
//! send before the transport is called (REQ-VAR-SHARE-02).
//!
//! [`HttpClient`] is the GPUI entity that owns an in-flight send. It holds the task, so
//! dropping it is a deliberate act: [`HttpClient::cancel`] drops it, which aborts the
//! connection and emits [`SendEvent::Cancelled`] for the Console (REQ-HTTP-12). A send is
//! never retried.
//!
//! Tests script a `FakeTransport` instead of touching the network, and run against a
//! loopback [`TestServer`] where they need a real socket (both behind the
//! `test-support` feature). What reaches a real server is [`ReqwestTransport`].

mod body;
mod client;
mod cookie_persistence;
mod cookie_transport;
mod cookies;
mod digest;
mod error;
pub mod event_source;
mod file_ref;
mod history;
mod pipeline;
mod prepare;
mod request;
mod request_auth;
mod reqwest_transport;
mod response;
mod spill;
#[cfg(any(test, feature = "test-support"))]
mod test_server;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod transport;

pub use api_model::url_for_display;
pub use client::{
    HttpClient, SecretKeyLookup, SendEvent, SendIdentity, SendInput, SendOutcome, SendOwner,
};
pub use cookie_persistence::{load_jar, save_jar, save_jar_latest};
pub use cookies::{CookieEntry, CookieError, CookieJar};
pub use error::TransportError;
pub use file_ref::{
    ConfirmedBodyFiles, check_body_files_confirmed, needs_confirmation, resolve_file_ref,
};
pub use history::{
    HISTORY_BODY_LIMIT, HistoryDraft, HistoryRecorder, SESSION_OPEN, SessionRow, SessionTotals,
};
pub use pipeline::{PipelineError, Warning, resolve_request};
pub use prepare::{Prepared, prepare, presend_warnings};
pub use request::{
    Header, MultipartField, MultipartValue, RequestBody, ResolvedRequest, SendSettings,
};
pub use request_auth::{AppliedAuth, apply_auth};
pub use reqwest_transport::ReqwestTransport;
pub use response::{
    Certificate, NetworkInfo, RedirectHop, Response, ResponseBody, ResponseVersion, Timings,
    TlsInfo,
};
pub use spill::{DEFAULT_MAX_BODY_LEN, DEFAULT_SPILL_LIMIT, SpillWriter, SpilledFile};
#[cfg(any(test, feature = "test-support"))]
pub use test_server::{ReceivedRequest, TestServer};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::FakeTransport;
pub use transport::Transport;

/// A URL as it may be printed: the scheme and nothing else. The resolved URL, its host
/// and its path carry secret values — a webhook token lives in the path (PRD §7) — and
/// [`crate::error::TransportError`]'s `Debug` redacts all of them (`error.rs`), so this
/// follows that rule. Used by `Debug` output only; the UI keeps the real URL through
/// [`crate::error::TransportError::user_message`]. [`crate::request::ResolvedRequest`]'s
/// `Debug` deviates deliberately — one
/// existing test file pins its narrower shape there (see `debug_url` in `request.rs`).
pub(crate) fn redacted_url(url: &url::Url) -> String {
    format!("{}://<redacted>", url.scheme())
}

/// A mutex's guard, poisoned or not. Every mutex in this crate guards state that stays
/// usable after a panic elsewhere — a client cache, a cookie jar, the requests a test
/// server recorded — so a poisoned lock is taken over rather than propagated.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
#[path = "body_encoding_tests.rs"]
mod body_encoding_tests;

#[cfg(test)]
#[path = "body_test_support.rs"]
mod body_test_support;

#[cfg(test)]
#[path = "cookie_test_support.rs"]
mod cookie_test_support;

#[cfg(test)]
#[path = "debug_redaction_tests.rs"]
mod debug_redaction_tests;

mod retention;

/// GraphQL over the HTTP engine (REQ-GQL-01).
pub mod graphql;

/// A `text/event-stream` response streamed as session events (REQ-SSE-01).
pub mod event_stream;

/// AWS Signature Version 4 signing (REQ-HTTP-06).
pub mod sigv4;

#[cfg(test)]
#[path = "sigv4_payload_tests.rs"]
mod sigv4_payload_tests;

/// JWT Bearer token signing (REQ-HTTP-06).
pub mod jwt;

#[cfg(test)]
#[path = "jwt_signing_tests.rs"]
mod jwt_signing_tests;

/// Applying the signing auth kinds on the send path (REQ-HTTP-06).
mod auth_pipeline;

#[cfg(test)]
#[path = "auth_pipeline_send_tests.rs"]
mod auth_pipeline_send_tests;

/// OAuth 2.0 client-credentials and password grants, and token refresh (REQ-HTTP-07).
pub mod oauth2_grants;

#[cfg(test)]
#[path = "oauth2_grants_edge_tests.rs"]
mod oauth2_grants_edge_tests;

/// Routing sends through the configured proxy (REQ-HTTP-11).
pub mod proxy;
/// The network settings for sessions that open their own socket (WebSocket, Socket.IO).
pub mod session_network;

#[cfg(test)]
#[path = "proxy_loopback_tests.rs"]
mod proxy_loopback_tests;

/// OAuth 2.0 authorization code with PKCE, and the legacy implicit grant, through the
/// system browser and a one-shot loopback callback (REQ-HTTP-07).
pub mod oauth2_pkce;

#[cfg(test)]
#[path = "oauth2_pkce_edge_tests.rs"]
mod oauth2_pkce_edge_tests;

/// Client certificates per host and a custom CA bundle on the send path (REQ-HTTP-10).
mod client_identity;

#[cfg(test)]
#[path = "client_identity_edge_tests.rs"]
mod client_identity_edge_tests;

/// OAuth 2.0 tokens in the keychain, and their refresh before a send (REQ-HTTP-07).
pub mod oauth2_tokens;

#[cfg(test)]
#[path = "oauth2_tokens_test_support.rs"]
mod oauth2_tokens_test_support;

#[cfg(test)]
#[path = "oauth2_tokens_send_tests.rs"]
mod oauth2_token_send_tests;

pub mod graphql_schema;

/// Schema-aware GraphQL completion, hover and validation (REQ-GQL-02).
pub mod graphql_assist;

/// OAuth 1.0 request signing (RFC 5849).
pub mod oauth1;
pub use auth_pipeline::apply_oauth1;

/// The GraphQL query builder's selection model: ticking schema paths into the query.
pub mod graphql_builder;

#[cfg(test)]
#[path = "client_identity_redirect_tests.rs"]
mod client_identity_redirect_tests;
