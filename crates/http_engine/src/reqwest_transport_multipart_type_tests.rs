//! A user `multipart/*` `Content-Type` on a form-data body is sent with the body's own
//! boundary, so the server can split the parts.

use std::collections::BTreeMap;

use api_model::Body;

use crate::body::resolve_body_files;
use crate::body_test_support::{entry, header_named, prepare_request, request, text_field};
use crate::{ReqwestTransport, TestServer, Transport};

async fn sent_content_type(
    user_type: &str,
) -> Result<(String, String), Box<dyn std::error::Error>> {
    let workspace = tempfile::tempdir()?;
    let server = TestServer::start().await?;
    let request = request(
        server.url(),
        Body::FormData {
            fields: vec![text_field("note", "hello")],
            extra: BTreeMap::new(),
        },
        vec![entry("Content-Type", user_type)],
    );
    let mut resolved = prepare_request(&request)?.resolved;
    resolved.body = resolve_body_files(resolved.body, workspace.path())?;
    ReqwestTransport::new(tokio::runtime::Handle::current())
        .send(resolved)
        .await?;
    let received = server.requests();
    let content_type = header_named(&received[0].headers, "Content-Type")
        .map(|header| header.value.clone())
        .unwrap_or_default();
    let body = String::from_utf8_lossy(&received[0].body).into_owned();
    Ok((content_type, body))
}

#[tokio::test]
async fn test_a_user_multipart_type_without_a_boundary_gets_the_bodys_boundary()
-> Result<(), Box<dyn std::error::Error>> {
    let (content_type, body) = sent_content_type("multipart/form-data").await?;
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap_or_else(|| panic!("the boundary is appended: {content_type}"));
    assert!(
        body.starts_with(&format!("--{boundary}")),
        "the appended boundary is the one framing the body"
    );
    Ok(())
}

#[tokio::test]
async fn test_a_user_multipart_type_with_its_own_boundary_is_sent_as_typed()
-> Result<(), Box<dyn std::error::Error>> {
    let (content_type, _) = sent_content_type("multipart/form-data; boundary=mine").await?;
    assert_eq!(content_type, "multipart/form-data; boundary=mine");
    Ok(())
}
