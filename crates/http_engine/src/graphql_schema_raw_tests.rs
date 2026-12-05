//! Raw introspection bytes: the schema cache stores the server's own JSON, so
//! `introspect_with_raw` hands back the exact answer bytes next to the parsed schema.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use variables::ScopeStack;

use super::introspect_with_raw;
use crate::graphql::GraphQlSendInput;
use crate::{FakeTransport, HttpClient, SendOwner};

const COUNTRIES: &str = include_str!("../tests/fixtures/graphql/countries_introspection.json");

fn input() -> GraphQlSendInput {
    GraphQlSendInput {
        request: GraphQlRequest {
            id: ItemId::new(),
            name: "schema".to_string(),
            url: "https://api.example.test/graphql".to_string(),
            headers: Vec::new(),
            auth: Auth::Inherit,
            query: "query Mine { me { id } }".to_string(),
            variables: String::new(),
            operation_name: None,
            settings: None,
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

#[gpui::test]
async fn introspect_returns_raw_json_with_schema(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));

    let introspection = client
        .update(cx, |client, cx| {
            introspect_with_raw(client, SendOwner::Shared, input(), None, cx)
        })
        .await
        .expect("the Countries schema parses");

    assert_eq!(
        introspection.raw,
        COUNTRIES.as_bytes(),
        "the raw bytes are the server's answer, byte for byte"
    );
    assert_eq!(introspection.schema.query_type.as_deref(), Some("Query"));
    assert!(introspection.schema.type_named("Country").is_some());
}
