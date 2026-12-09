//! The schema cache keys an endpoint by its URL with non-secret variables filled in:
//! each environment's `{{base}}` is its own entry, and a secret placeholder keys the
//! same before and after its value loads.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{Auth, GraphQlRequest, ItemId, SecretValues, Variable, VariableKind};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient};
use storage::LocalStore;
use time::OffsetDateTime;
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{SchemaStatus, cache_url, install_schema_store};
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

fn variable(key: &str, value: Option<&str>, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        value: value.map(str::to_string),
        kind,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn environment(base: &str) -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![
            variable("base", Some(base), VariableKind::Default),
            variable("token", None, VariableKind::Secret),
        ],
    );
    scopes
}

#[test]
fn test_the_cache_url_fills_in_shared_variables_only() {
    let mut scopes = environment("https://staging.example.test");
    let url = "{{base}}/graphql?key={{token}}&id={{$guid}}&x={{unbound}}";
    let before = cache_url(url, &scopes);
    assert_eq!(
        before,
        "https://staging.example.test/graphql?key={{token}}&id={{$guid}}&x={{unbound}}"
    );
    scopes.set_local_value("token", "token-REDACTED-example");
    assert_eq!(
        cache_url(url, &scopes),
        before,
        "loading the secret's value does not change the key"
    );
}

#[test]
fn test_each_environment_keys_its_own_entry() {
    let url = "{{base}}/graphql";
    assert_ne!(
        cache_url(url, &environment("https://staging.example.test")),
        cache_url(url, &environment("https://prod.example.test"))
    );
}

#[gpui::test]
fn test_switching_environment_loads_that_environments_cached_schema(cx: &mut TestAppContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    store
        .graphql_schemas()
        .put(
            "https://prod.example.test/graphql",
            &SecretValues::new(),
            COUNTRIES,
            OffsetDateTime::now_utc(),
        )
        .expect("the schema caches");
    let store = Arc::new(Mutex::new(store));
    let transport = FakeTransport::new(cx.executor());
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install_schema_store(store.clone(), cx);
    });
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("{{base}}/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| GraphQlEditor::new(request, window, cx));
    editor.update(cx, |editor, cx| {
        editor.set_scopes(environment("https://staging.example.test"), cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        !matches!(
            editor.read_with(cx, |editor, _| editor.schema_status().clone()),
            SchemaStatus::Loaded { .. }
        ),
        "staging has nothing cached"
    );

    editor.update(cx, |editor, cx| {
        editor.set_scopes(environment("https://prod.example.test"), cx)
    });
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        matches!(
            editor.read_with(cx, |editor, _| editor.schema_status().clone()),
            SchemaStatus::Loaded { .. }
        ),
        "prod's cached schema loads"
    );
}
