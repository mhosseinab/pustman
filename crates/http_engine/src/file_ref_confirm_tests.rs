//! Body file references that can point outside the workspace are read only once the
//! user confirmed them; a plain relative reference needs no confirmation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_model::{Auth, Body, HttpRequest, ItemId, Method};
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use variables::{ScopeKind, ScopeStack};

use super::{ConfirmedBodyFiles, check_body_files_confirmed, needs_confirmation};
use crate::{
    FakeTransport, HttpClient, MultipartField, MultipartValue, PipelineError, RequestBody,
    SendInput, TransportError,
};

#[test]
fn test_absolute_and_climbing_references_need_confirmation() {
    let none = BTreeSet::new();
    assert!(needs_confirmation(Path::new("/etc/passwd"), &none));
    assert!(needs_confirmation(Path::new("../outside.bin"), &none));
    assert!(needs_confirmation(
        Path::new("data/../../outside.bin"),
        &none
    ));
    assert!(!needs_confirmation(Path::new("data/upload.bin"), &none));
}

#[test]
fn test_a_confirmed_reference_needs_no_further_confirmation() {
    let confirmed = BTreeSet::from([PathBuf::from("/tmp/picked.bin")]);
    assert!(!needs_confirmation(
        Path::new("/tmp/picked.bin"),
        &confirmed
    ));
    assert!(needs_confirmation(Path::new("/tmp/other.bin"), &confirmed));
}

#[test]
fn test_an_unconfirmed_multipart_file_refuses_the_body() {
    let body = RequestBody::Multipart(vec![MultipartField {
        name: String::from("upload"),
        content_type: None,
        value: MultipartValue::File(PathBuf::from("/home/someone/.ssh/id_ed25519")),
    }]);
    let error = check_body_files_confirmed(&body, &BTreeSet::new())
        .expect_err("the planted file is refused");
    assert!(matches!(error, TransportError::FileOutsideWorkspace { .. }));
    assert!(
        !format!("{error:?}").contains(".ssh"),
        "Debug never carries the path"
    );
}

fn file_request(file: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: String::from("upload"),
        method: Method::Post,
        url: String::from("https://example.test/upload"),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::Binary {
            file: file.to_owned(),
            extra: BTreeMap::new(),
        },
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn send_input(request: HttpRequest) -> SendInput {
    SendInput {
        request,
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_kind: ScopeKind, _name: &str| None),
    }
}

#[gpui::test]
async fn test_a_send_never_reaches_the_transport_with_an_unconfirmed_outside_file(
    cx: &mut TestAppContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "never");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(file_request("/etc/hosts")), cx)
        })
        .await;
    assert!(matches!(
        result,
        Err(PipelineError::Transport(
            TransportError::FileOutsideWorkspace { .. }
        ))
    ));
    assert!(transport.requests().is_empty(), "nothing was read or sent");
}

#[gpui::test]
async fn test_a_confirmed_outside_file_is_sent(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "ok");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| ConfirmedBodyFiles::confirm("/etc/hosts", cx));
    let result = client
        .update(cx, |client, cx| {
            client.send_request(send_input(file_request("/etc/hosts")), cx)
        })
        .await;
    assert!(result.is_ok(), "{:?}", result.err());
    assert_eq!(transport.requests().len(), 1);
}
