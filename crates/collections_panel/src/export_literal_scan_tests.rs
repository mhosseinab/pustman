//! The export's literal-credential warning makes the import's checks: credential query
//! parameters, the unmodelled fields of a basic, bearer or API-key auth, GraphQL
//! variables, and a value that holds a reference plus literal text. Fixture values are
//! obviously fake.

use std::collections::BTreeMap;

use api_model::{
    Auth, Body, Child, Collection, GraphQlRequest, HttpRequest, ItemId, KeyValue, Method, Request,
};
use serde_json::json;

use super::literal_credentials;

fn http(name: &str) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: name.to_owned(),
        method: Method::Get,
        url: "https://api.test/users".to_owned(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn graphql(name: &str) -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: name.to_owned(),
        url: "https://api.test/graphql".to_owned(),
        headers: Vec::new(),
        auth: Auth::Inherit,
        query: "{ users { id } }".to_owned(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn row(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(value.to_owned()),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

fn collection_of(requests: Vec<Request>) -> Collection {
    Collection {
        id: ItemId::new(),
        name: "Users API".to_owned(),
        description: None,
        auth: Auth::None,
        variables: Vec::new(),
        order: Vec::new(),
        children: requests.into_iter().map(Child::Request).collect(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn export_names_a_request_with_a_literal_credential_in_its_query() {
    let mut in_url = http("Key in URL");
    in_url.url = "https://api.test/users?api_key=token-REDACTED-example".to_owned();
    let mut in_params = http("Key in params");
    in_params.params = vec![row("api_key", "token-REDACTED-example")];
    let mut templated = http("Templated key");
    templated.params = vec![row("api_key", "{{api_key}}")];

    assert_eq!(
        literal_credentials(&collection_of(vec![
            Request::Http(in_url),
            Request::Http(in_params),
            Request::Http(templated),
        ])),
        vec!["Key in URL".to_owned(), "Key in params".to_owned()]
    );
}

#[test]
fn export_names_a_request_whose_auth_extra_fields_carry_a_literal_credential() {
    let mut request = http("Bearer extra");
    request.auth = Auth::Bearer {
        token: Some("{{token}}".to_owned()),
        extra: BTreeMap::from([("password".to_owned(), json!("token-REDACTED-example"))]),
    };
    assert_eq!(
        literal_credentials(&collection_of(vec![Request::Http(request)])),
        vec!["Bearer extra".to_owned()]
    );
}

#[test]
fn export_names_a_graphql_request_whose_variables_carry_a_literal_credential() {
    let mut request = graphql("Login mutation");
    request.variables = r#"{"password": "token-REDACTED-example"}"#.to_owned();
    let mut clean = graphql("Clean query");
    clean.variables = r#"{"password": "{{password}}"}"#.to_owned();
    assert_eq!(
        literal_credentials(&collection_of(vec![
            Request::GraphQl(request),
            Request::GraphQl(clean),
        ])),
        vec!["Login mutation".to_owned()]
    );
}

#[test]
fn export_judges_a_reference_with_literal_text_around_it_as_literal_like_import() {
    let mut request = http("Prefixed reference");
    request.auth = Auth::Bearer {
        token: Some("token-REDACTED-{{suffix}}".to_owned()),
        extra: BTreeMap::new(),
    };
    assert_eq!(
        literal_credentials(&collection_of(vec![Request::Http(request)])),
        vec!["Prefixed reference".to_owned()]
    );
}
