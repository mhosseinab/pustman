//! A Digest answer that cannot be sent — a file body would be read again — is refused
//! before the challenge is even read, so a 401 whose challenge is malformed still names
//! the real reason, and no password hash is computed for nothing.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Body, DigestAlgorithm, Method};
use gpui::{AppContext, TestAppContext};

use crate::digest::digest_test_support::{ScriptedTransport, digest_request, response, send_input};
use crate::{HttpClient, Warning};

#[gpui::test]
async fn test_a_file_body_is_named_even_when_the_challenge_is_malformed(cx: &mut TestAppContext) {
    let transport = ScriptedTransport::new([
        response(401, &[r#"Digest qop="auth""#], ""),
        response(200, &[], "never asked for"),
    ]);
    let body = Body::Binary {
        file: "upload-example.bin".to_string(),
        extra: BTreeMap::new(),
    };
    let request = digest_request(Method::Post, DigestAlgorithm::Sha256, body);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));

    let outcome = client
        .update(cx, |client, cx| {
            client.send_request(send_input(request), cx)
        })
        .await
        .expect("the send completes");

    assert_eq!(
        transport.requests().len(),
        1,
        "the challenge is not answered"
    );
    let message = outcome
        .warnings
        .iter()
        .find_map(|warning| match warning {
            Warning::AuthUnsupported { .. } => Some(warning.user_message()),
            _ => None,
        })
        .expect("the user is told why");
    assert!(message.contains("file or form-data body"), "{message}");
}
