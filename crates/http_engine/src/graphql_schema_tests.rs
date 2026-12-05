//! Schema introspection: the standard query goes out through `HttpClient`, the
//! answer parses into a `GraphQlSchema`, and a refusal, junk or an oversized answer is a
//! typed error.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId, KeyValue};
use gpui::{AppContext, TestAppContext};
use secrets::MemorySecretStore;
use variables::ScopeStack;

use super::{GraphQlSchema, INTROSPECTION_LIMIT, IntrospectionError, TypeKind, introspect};
use crate::graphql::GraphQlSendInput;
use crate::{FakeTransport, HttpClient, RequestBody, ResolvedRequest, SendOwner};

const COUNTRIES: &str = include_str!("../tests/fixtures/graphql/countries_introspection.json");
const DEPRECATIONS: &str =
    include_str!("../tests/fixtures/graphql/deprecations_introspection.json");

fn input(auth: Auth, headers: Vec<KeyValue>) -> GraphQlSendInput {
    GraphQlSendInput {
        request: GraphQlRequest {
            id: ItemId::new(),
            name: "schema".to_string(),
            url: "https://api.example.test/graphql".to_string(),
            headers,
            auth,
            query: "query Mine { me { id } }".to_string(),
            variables: "{\"n\": 1}".to_string(),
            operation_name: Some("Mine".to_string()),
            settings: None,
            extra: BTreeMap::new(),
        },
        ancestors: Vec::new(),
        scopes: ScopeStack::new(),
        secrets: Arc::new(MemorySecretStore::new()),
        secret_key: Arc::new(|_, _| None),
    }
}

async fn run(
    cx: &mut TestAppContext,
    transport: &FakeTransport,
    input: GraphQlSendInput,
) -> Result<GraphQlSchema, IntrospectionError> {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    client
        .update(cx, |client, cx| {
            introspect(client, SendOwner::Shared, input, None, cx)
        })
        .await
}

fn header<'a>(request: &'a ResolvedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

#[gpui::test]
async fn introspect_parses_types_fields_args_and_descriptions(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);

    let schema = run(cx, &transport, input(Auth::Inherit, Vec::new()))
        .await
        .expect("the Countries schema parses");

    assert_eq!(schema.query_type.as_deref(), Some("Query"));
    assert_eq!(schema.mutation_type, None);
    let query = schema.type_named("Query").expect("a Query type");
    assert_eq!(query.kind, TypeKind::Object);
    let country = query
        .fields
        .iter()
        .find(|field| field.name == "country")
        .expect("Query.country");
    let code = country.args.first().expect("country(code:)");
    assert_eq!(code.name, "code");
    assert_eq!(code.ty.to_string(), "ID!");
    assert_eq!(country.ty.to_string(), "Country");
    let countries = query
        .fields
        .iter()
        .find(|field| field.name == "countries")
        .expect("Query.countries");
    assert_eq!(countries.ty.to_string(), "[Country!]!");

    let filter = schema
        .type_named("CountryFilterInput")
        .expect("an input object");
    assert_eq!(filter.kind, TypeKind::InputObject);
    assert!(filter.input_fields.iter().any(|field| field.name == "code"));
    let string = schema.type_named("String").expect("String");
    assert!(
        string
            .description
            .as_deref()
            .is_some_and(|text| text.contains("textual data")),
        "descriptions are kept: {:?}",
        string.description
    );
    let kind = schema.type_named("__TypeKind").expect("an enum");
    assert_eq!(kind.kind, TypeKind::Enum);
    assert!(
        kind.enum_values
            .iter()
            .any(|value| value.name == "INPUT_OBJECT")
    );
    let fields = schema
        .type_named("__Type")
        .and_then(|ty| ty.fields.iter().find(|field| field.name == "fields"))
        .expect("__Type.fields");
    let include = fields.args.first().expect("includeDeprecated");
    assert_eq!(include.default_value.as_deref(), Some("false"));
}

#[gpui::test]
async fn introspection_disabled_reports_server_message(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(
        cx.executor(),
        200,
        r#"{"errors":[{"message":"GraphQL introspection is not allowed by Apollo Server"}]}"#,
    );

    let error = run(cx, &transport, input(Auth::Inherit, Vec::new()))
        .await
        .expect_err("introspection is refused");

    assert_eq!(
        error,
        IntrospectionError::Disabled {
            message: "GraphQL introspection is not allowed by Apollo Server".to_string()
        }
    );
    assert!(error.to_string().contains("not allowed by Apollo Server"));

    let transport = FakeTransport::with_response(cx.executor(), 200, "<html>gateway</html>");
    let error = run(cx, &transport, input(Auth::Inherit, Vec::new()))
        .await
        .expect_err("not JSON");
    assert!(
        matches!(error, IntrospectionError::Unreadable { .. }),
        "{error:?}"
    );
}

#[gpui::test]
async fn introspect_sends_request_auth_headers(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let auth = Auth::Bearer {
        token: Some("token-REDACTED-example".to_string()),
        extra: BTreeMap::new(),
    };
    let headers = vec![KeyValue {
        key: "X-Tenant".to_string(),
        value: Some("acme".to_string()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }];

    run(cx, &transport, input(auth, headers))
        .await
        .expect("the schema parses");

    let sent = transport.requests();
    let sent = sent.first().expect("one request");
    assert_eq!(
        header(sent, "authorization"),
        Some("Bearer token-REDACTED-example")
    );
    assert_eq!(header(sent, "x-tenant"), Some("acme"));
    let RequestBody::Bytes(bytes) = &sent.body else {
        panic!("a GraphQL body is bytes");
    };
    let body: serde_json::Value = serde_json::from_slice(bytes).expect("a JSON body");
    assert_eq!(body["operationName"], "IntrospectionQuery");
    let query = body["query"].as_str().expect("a query");
    assert!(
        query.contains("__schema"),
        "the introspection query went out"
    );
    assert!(!query.contains("Mine"), "the editor's own query did not");
}

#[gpui::test]
async fn oversized_schema_is_refused(cx: &mut TestAppContext) {
    let limit = usize::try_from(INTROSPECTION_LIMIT).expect("the limit fits");
    let mut body = Vec::with_capacity(limit + 1);
    body.extend_from_slice(COUNTRIES.as_bytes());
    body.resize(limit + 1, b' ');
    let transport = FakeTransport::with_response(cx.executor(), 200, body);

    let error = run(cx, &transport, input(Auth::Inherit, Vec::new()))
        .await
        .expect_err("over the limit");

    assert_eq!(
        error,
        IntrospectionError::TooLarge {
            size: INTROSPECTION_LIMIT + 1
        }
    );
}

#[gpui::test]
async fn deprecated_fields_are_marked(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, DEPRECATIONS);

    let schema = run(cx, &transport, input(Auth::Inherit, Vec::new()))
        .await
        .expect("the schema parses");

    let query = schema.type_named("Query").expect("Query");
    let deprecated: Vec<_> = query
        .fields
        .iter()
        .map(|field| (field.name.as_str(), field.deprecation.as_deref()))
        .collect();
    assert_eq!(
        deprecated,
        vec![("user", None), ("me", Some("Use `user`."))]
    );
    let role = schema.type_named("Role").expect("Role");
    let root = role
        .enum_values
        .iter()
        .find(|value| value.name == "ROOT")
        .expect("ROOT");
    assert_eq!(root.deprecation.as_deref(), Some("Merged into ADMIN."));
}
