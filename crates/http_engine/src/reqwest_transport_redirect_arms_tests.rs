//! Each redirect status's method rule, the two switches that stop following, and the
//! Host header a hop never carries over (REQ-HTTP-09).

use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};
use crate::{ReqwestTransport, TestServer, Transport, TransportError};

fn post(url: &str, headers: Vec<Header>, settings: SendSettings) -> ResolvedRequest {
    ResolvedRequest::new(
        api_model::Method::Post,
        url,
        headers,
        RequestBody::Bytes(b"payload".to_vec()),
        settings,
    )
    .expect("a valid request")
}

fn transport() -> ReqwestTransport {
    ReqwestTransport::new(tokio::runtime::Handle::current())
}

#[tokio::test]
async fn a_301_turns_a_post_into_a_get_without_its_body() {
    let server = TestServer::start_redirects(&[301]).await.expect("server");

    transport()
        .send(post(
            server.url().as_str(),
            Vec::new(),
            SendSettings::default(),
        ))
        .await
        .expect("the redirected response");

    let received = server.requests();
    assert_eq!(received.len(), 2);
    assert_eq!(received[1].method, "GET");
    assert!(received[1].body.is_empty());
}

#[tokio::test]
async fn a_301_keeps_the_post_when_the_request_asks_for_its_original_method() {
    let server = TestServer::start_redirects(&[301]).await.expect("server");
    let settings = SendSettings {
        follow_original_method: true,
        ..SendSettings::default()
    };

    transport()
        .send(post(server.url().as_str(), Vec::new(), settings))
        .await
        .expect("the redirected response");

    let received = server.requests();
    assert_eq!(received[1].method, "POST");
    assert_eq!(received[1].body, b"payload");
}

#[tokio::test]
async fn a_303_turns_a_post_into_a_get_even_when_the_original_method_is_asked_for() {
    let server = TestServer::start_redirects(&[303]).await.expect("server");
    let settings = SendSettings {
        follow_original_method: true,
        ..SendSettings::default()
    };

    transport()
        .send(post(server.url().as_str(), Vec::new(), settings))
        .await
        .expect("the redirected response");

    assert_eq!(server.requests()[1].method, "GET");
}

#[tokio::test]
async fn a_308_resends_the_post_with_its_body() {
    let server = TestServer::start_redirects(&[308]).await.expect("server");

    transport()
        .send(post(
            server.url().as_str(),
            Vec::new(),
            SendSettings::default(),
        ))
        .await
        .expect("the redirected response");

    let received = server.requests();
    assert_eq!(received[1].method, "POST");
    assert_eq!(received[1].body, b"payload");
}

#[tokio::test]
async fn with_follow_redirects_off_the_redirect_is_the_response() {
    let server = TestServer::start_redirects(&[302]).await.expect("server");
    let settings = SendSettings {
        follow_redirects: false,
        ..SendSettings::default()
    };

    let response = transport()
        .send(post(server.url().as_str(), Vec::new(), settings))
        .await
        .expect("the redirect itself");

    assert_eq!(response.status, 302);
    assert_eq!(server.requests().len(), 1, "the Location was not followed");
}

#[tokio::test]
async fn with_max_redirects_zero_the_first_redirect_is_too_many() {
    let server = TestServer::start_redirects(&[302]).await.expect("server");
    let settings = SendSettings {
        max_redirects: 0,
        ..SendSettings::default()
    };

    let result = transport()
        .send(post(server.url().as_str(), Vec::new(), settings))
        .await;

    match result {
        Err(TransportError::TooManyRedirects { chain }) => {
            assert_eq!(chain.len(), 1, "the chain ends on the hop not followed");
            assert_eq!(chain[0].status, 302);
        }
        other => panic!("expected TooManyRedirects, got {other:?}"),
    }
    assert_eq!(server.requests().len(), 1, "no hop was sent");
}

#[tokio::test]
async fn a_redirect_hop_does_not_carry_the_requests_own_host_header() {
    let server = TestServer::start_redirects(&[307]).await.expect("server");
    let custom_host = "custom-host.example.test";

    transport()
        .send(post(
            server.url().as_str(),
            vec![
                Header::new("Host", custom_host),
                Header::new("X-Kept", "yes"),
            ],
            SendSettings::default(),
        ))
        .await
        .expect("the redirected response");

    let received = server.requests();
    let host_of = |index: usize| {
        received[index]
            .headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case("host"))
            .map(|header| header.value.clone())
    };
    assert_eq!(
        host_of(0).as_deref(),
        Some(custom_host),
        "the first hop sent it"
    );
    assert_ne!(
        host_of(1).as_deref(),
        Some(custom_host),
        "the hop's Host is its own URL's"
    );
    assert!(
        received[1]
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("x-kept")),
        "other headers still follow"
    );
}
