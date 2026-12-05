//! The edges of applying AWS SigV4 and JWT Bearer, beyond the `auth_pipeline::`
//! Verify tests: the JWT query parameter, file bodies and unsigned payload, redirects, and
//! signing failures reported without values. Fixture credentials are obviously fake
//! (`.agents/rules/tests.md`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use api_model::{
    ApiKeyLocation, Auth, AwsSigV4Auth, EffectiveAuth, GraphQlRequest, ItemId, JwtAlgorithm,
    JwtBearerAuth, Method, SecretValues, effective_auth, redact_url,
};
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use serde_json::json;
use variables::ScopeStack;

use crate::graphql::GraphQlSendInput;
use crate::pipeline::Warning;
use crate::request_auth::apply_auth_at;
use crate::{
    AppliedAuth, FakeTransport, HttpClient, RequestBody, ResolvedRequest, SendOwner, SendSettings,
};
use sha2::{Digest, Sha256};

const AWS_SECRET: &str = "token-REDACTED-aws-secret-key";
const JWT_SECRET: &str = "token-REDACTED-jwt-shared-secret";

fn aws() -> AwsSigV4Auth {
    AwsSigV4Auth {
        access_key: "AKIDEXAMPLE".to_string(),
        secret_key: AWS_SECRET.to_string(),
        session_token: None,
        region: "us-east-1".to_string(),
        service: "s3".to_string(),
        ..AwsSigV4Auth::default()
    }
}

fn jwt() -> JwtBearerAuth {
    JwtBearerAuth {
        algorithm: JwtAlgorithm::Hs256,
        secret_or_key: JWT_SECRET.to_string(),
        payload: r#"{"sub":"user-42"}"#.to_string(),
        ..JwtBearerAuth::default()
    }
}

fn request(body: RequestBody, keep_authorization: bool) -> ResolvedRequest {
    let settings = SendSettings {
        keep_authorization,
        ..SendSettings::default()
    };
    ResolvedRequest::new(
        Method::Put,
        "https://bucket.example.test/key?x=1",
        Vec::new(),
        body,
        settings,
    )
    .expect("a valid URL")
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_764_590_400)
}

/// Apply `auth` to `request` with every field taken as written.
fn apply(request: &mut ResolvedRequest, auth: &Auth) -> (AppliedAuth, Vec<String>) {
    let mut wire_secrets = Vec::new();
    let applied = apply_auth_at(request, auth, &[], str::to_string, now(), &mut wire_secrets);
    (applied, wire_secrets)
}

fn header<'a>(request: &'a ResolvedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

/// The user-facing text of the warning `applied` becomes.
fn warning_text(applied: &AppliedAuth) -> String {
    Warning::for_auth(applied)
        .expect("a failed signing is told")
        .user_message()
}

#[test]
fn a_jwt_in_the_query_uses_the_param_name_and_is_masked() {
    let mut auth = jwt();
    auth.add_to = ApiKeyLocation::Query;
    auth.extra
        .insert("queryParamKey".to_string(), json!("access_token"));
    let token = crate::jwt::sign(&auth).expect("the token signs");
    let mut sent = request(RequestBody::None, false);

    let (applied, wire_secrets) = apply(&mut sent, &Auth::JwtBearer(auth));

    assert_eq!(applied, AppliedAuth::Applied);
    assert_eq!(header(&sent, "authorization"), None);
    assert_eq!(
        sent.url.query(),
        Some(format!("x=1&access_token={token}").as_str())
    );
    let secrets = SecretValues::from_values(wire_secrets);
    let shown = redact_url(sent.url.as_str(), &secrets);
    assert!(!shown.contains(&token), "{shown}");
    assert!(
        !secrets.is_empty() && secrets.refused_count() == 0,
        "the token and secret are registered"
    );
}

#[test]
fn signing_turns_off_keeping_authorization_across_redirects() {
    for auth in [Auth::AwsSigV4(aws()), Auth::JwtBearer(jwt())] {
        let mut sent = request(RequestBody::Bytes(b"{}".to_vec()), true);
        let (applied, _) = apply(&mut sent, &auth);
        assert_eq!(applied, AppliedAuth::Applied, "{auth:?}");
        assert!(
            !sent.settings.keep_authorization,
            "a signature or token never follows a redirect: {auth:?}"
        );
    }
}

#[test]
fn a_file_body_is_not_signed_without_unsigned_payload() {
    let mut sent = request(RequestBody::File("upload-example.bin".into()), false);

    let (applied, wire_secrets) = apply(&mut sent, &Auth::AwsSigV4(aws()));

    assert!(
        matches!(applied, AppliedAuth::Unsupported { .. }),
        "{applied:?}"
    );
    assert_eq!(header(&sent, "authorization"), None, "nothing was signed");
    assert!(wire_secrets.is_empty());
    let message = warning_text(&applied);
    assert!(message.contains("Unsigned payload"), "{message}");
}

#[test]
fn unsigned_payload_signs_a_file_body_without_reading_it() {
    let mut auth = aws();
    auth.set_unsigned_payload(true);
    let mut sent = request(RequestBody::File("upload-example.bin".into()), false);

    let (applied, _) = apply(&mut sent, &Auth::AwsSigV4(auth));

    assert_eq!(applied, AppliedAuth::Applied);
    assert_eq!(
        header(&sent, "x-amz-content-sha256"),
        Some("UNSIGNED-PAYLOAD")
    );
    assert!(header(&sent, "authorization").is_some());
}

#[test]
fn unsigned_payload_round_trips_our_json_and_defaults_off() {
    let mut auth = aws();
    assert!(!auth.unsigned_payload());
    auth.set_unsigned_payload(true);
    let text = serde_json::to_string(&Auth::AwsSigV4(auth.clone())).expect("serializes");
    assert!(text.contains(r#""unsigned_payload":true"#), "{text}");
    let back: Auth = serde_json::from_str(&text).expect("reads back");
    let Auth::AwsSigV4(back) = back else {
        panic!("expected AWS SigV4");
    };
    assert!(back.unsigned_payload());

    auth.set_unsigned_payload(false);
    let text = serde_json::to_string(&Auth::AwsSigV4(auth)).expect("serializes");
    assert!(!text.contains("unsigned_payload"), "{text}");
}

#[test]
fn an_empty_secret_key_is_an_incomplete_auth() {
    let mut auth = aws();
    auth.secret_key.clear();
    let mut sent = request(RequestBody::None, false);

    let (applied, _) = apply(&mut sent, &Auth::AwsSigV4(auth));

    assert_eq!(
        applied,
        AppliedAuth::Incomplete {
            kind: "AWS Signature",
            missing: "secret key"
        }
    );
    assert_eq!(header(&sent, "authorization"), None);
}

#[test]
fn a_bad_jwt_key_is_reported_without_the_key() {
    let key = "token-REDACTED-not-a-pem-key";
    let mut auth = jwt();
    auth.algorithm = JwtAlgorithm::Rs256;
    auth.secret_or_key = key.to_string();
    let mut sent = request(RequestBody::None, false);

    let (applied, wire_secrets) = apply(&mut sent, &Auth::JwtBearer(auth));

    assert_eq!(header(&sent, "authorization"), None, "nothing was sent");
    assert!(wire_secrets.is_empty());
    let message = warning_text(&applied);
    assert!(message.contains("PEM private key"), "{message}");
    assert!(!message.contains(key), "{message}");
    assert!(!format!("{applied:?}").contains(key));
}

#[test]
fn the_effective_signing_auths_debug_masks_their_secrets() {
    let mut aws = aws();
    aws.session_token = Some("token-REDACTED-aws-session".to_string());
    let aws = Auth::AwsSigV4(aws);
    let jwt = Auth::JwtBearer(jwt());
    for auth in [&aws, &jwt] {
        let (effective, _) = effective_auth(&[auth]);
        assert!(
            matches!(
                effective,
                EffectiveAuth::AwsSigV4(_) | EffectiveAuth::JwtBearer(_)
            ),
            "{effective:?}"
        );
        let debug = format!("{effective:?}");
        for secret in [
            AWS_SECRET,
            "token-REDACTED-aws-session",
            JWT_SECRET,
            "user-42",
        ] {
            assert!(!debug.contains(secret), "{debug}");
        }
    }
}

#[gpui::test]
async fn a_graphql_send_is_signed_over_the_body_it_sends(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, r#"{"data":{}}"#);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let auth = aws();
    let input = GraphQlSendInput {
        request: GraphQlRequest {
            id: ItemId::new(),
            name: "signed graphql".to_string(),
            url: "https://api.example.test/graphql".to_string(),
            headers: Vec::new(),
            auth: Auth::AwsSigV4(auth.clone()),
            query: "query { items { id } }".to_string(),
            variables: "{\"n\": 1}".to_string(),
            operation_name: None,
            settings: None,
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    };

    let outcome = client
        .update(cx, |client, cx| {
            client.send_graphql(SendOwner::Shared, input, None, cx)
        })
        .expect("the GraphQL request builds")
        .await
        .expect("the send completes");

    assert_eq!(outcome.auth, AppliedAuth::Applied);
    let sent = transport.requests();
    let sent = sent.first().expect("one request");
    let RequestBody::Bytes(bytes) = &sent.body else {
        panic!("a GraphQL body is bytes");
    };
    assert!(
        String::from_utf8_lossy(bytes).contains("items"),
        "the encoded GraphQL body went out"
    );
    // S3 sends the payload hash it signed: it is the hash of the GraphQL body that went
    // out, not of the template's.
    let signed_hash = header(sent, "x-amz-content-sha256").expect("the signed payload hash");
    let sent_hash = hex::encode(Sha256::digest(bytes));
    assert_eq!(signed_hash, sent_hash);
    assert!(header(sent, "authorization").is_some());
}
