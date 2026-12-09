//! How a redirect rewrites the method and the payload headers (REQ-HTTP-09).

use crate::request::{Header, RequestBody, ResolvedRequest, SendSettings};
use crate::{ReqwestTransport, TestServer, Transport};

fn has_header(headers: &[Header], name: &str) -> bool {
    headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case(name))
}

#[tokio::test]
async fn test_a_303_keeps_a_head_request_as_head() {
    let server = TestServer::start_redirects(&[303])
        .await
        .expect("the redirecting server");
    let request = ResolvedRequest::new(
        api_model::Method::Head,
        server.url().as_str(),
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .expect("a valid request");

    ReqwestTransport::new(tokio::runtime::Handle::current())
        .send(request)
        .await
        .expect("the redirected response");

    let received = server.requests();
    assert_eq!(received.len(), 2);
    assert_eq!(received[1].method, "HEAD");
}

#[tokio::test]
async fn test_a_redirect_rewritten_to_get_drops_every_payload_header() {
    let server = TestServer::start_redirects(&[303])
        .await
        .expect("the redirecting server");
    let request = ResolvedRequest::new(
        api_model::Method::Post,
        server.url().as_str(),
        vec![
            Header::new("Content-Encoding", "identity"),
            Header::new("Content-Language", "en"),
            Header::new("Content-Location", "/draft"),
            Header::new("X-Kept", "yes"),
        ],
        RequestBody::Bytes(b"payload".to_vec()),
        SendSettings::default(),
    )
    .expect("a valid request");

    ReqwestTransport::new(tokio::runtime::Handle::current())
        .send(request)
        .await
        .expect("the redirected response");

    let received = server.requests();
    assert_eq!(received.len(), 2);
    let hop = &received[1].headers;
    assert_eq!(received[1].method, "GET");
    for name in [
        "Content-Encoding",
        "Content-Language",
        "Content-Location",
        "Transfer-Encoding",
        "Trailer",
    ] {
        assert!(!has_header(hop, name), "{name} survived the rewrite");
    }
    assert!(has_header(hop, "X-Kept"));
}
