//! The schema cache's key never carries a secret: a secret the URL contains — a secret
//! variable's local value or the Auth tab's literal credential — is masked in the stored
//! key, and a secret too short to mask (`api_model::MIN_SECRET_CHARS`) makes the tab
//! refuse to cache at all. Fixture credentials are obviously fake.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use api_model::{
    Auth, GraphQlRequest, ItemId, MASK, MIN_SECRET_CHARS, SecretValues, Variable, VariableKind,
};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use storage::{GRAPHQL_SCHEMA_KEY_PREFIX, LocalStore};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};
use workspace::Workspace;

use super::{SchemaStatus, install_schema_store};
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");
const API_KEY: &str = "key-REDACTED-example";
const TOKEN: &str = "token-REDACTED-example";

/// A GraphQL tab for `url` with `auth`, the schema cache in a fresh in-memory store.
fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
    auth: Auth,
) -> (
    Entity<GraphQlEditor>,
    Arc<Mutex<LocalStore>>,
    &'a mut VisualTestContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        install_schema_store(store.clone(), cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: url.to_string(),
        headers: Vec::new(),
        auth,
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    (editor, store, cx)
}

fn fetch(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        editor.read_with(cx, |editor, _| matches!(
            editor.schema_status(),
            SchemaStatus::Loaded { .. }
        )),
        "the fetched schema is shown either way"
    );
}

/// Every schema cache key in the store.
fn cache_keys(store: &Arc<Mutex<LocalStore>>) -> Vec<String> {
    store
        .lock()
        .expect("the store is not poisoned")
        .kv()
        .list()
        .expect("the kv table lists")
        .into_iter()
        .map(|row| row.key)
        .filter(|key| key.starts_with(GRAPHQL_SCHEMA_KEY_PREFIX))
        .collect()
}

fn secret_variable(key: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: None,
        kind: VariableKind::Secret,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

#[gpui::test]
fn test_a_secret_variable_value_in_the_url_is_masked_in_the_cache_key(cx: &mut TestAppContext) {
    let url = format!("https://countries.example.test/graphql?api_key={API_KEY}");
    let (editor, store, cx) = open_editor(cx, &url, Auth::None);
    let mut scopes = ScopeStack::new();
    scopes.push(ScopeKind::Environment, vec![secret_variable("api_key")]);
    scopes.set_local_value("api_key", API_KEY);
    editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx));
    cx.run_until_parked();

    fetch(&editor, cx);

    let keys = cache_keys(&store);
    assert_eq!(keys.len(), 1, "the schema is cached once: {keys:?}");
    assert!(
        keys.iter().all(|key| !key.contains(API_KEY)),
        "the secret never reaches the key: {keys:?}"
    );
    assert!(keys.iter().all(|key| key.contains(MASK)), "{keys:?}");
    assert!(
        store
            .lock()
            .expect("the store is not poisoned")
            .graphql_schemas()
            .get(&url, &SecretValues::from_values([API_KEY]))
            .expect("the cache reads")
            .is_some(),
        "the entry is found again under the masked key"
    );
}

#[gpui::test]
fn test_a_literal_auth_credential_in_the_url_is_masked_in_the_cache_key(cx: &mut TestAppContext) {
    let url = format!("https://countries.example.test/graphql?access_token={TOKEN}");
    let auth = Auth::Bearer {
        token: Some(TOKEN.to_string()),
        extra: BTreeMap::new(),
    };
    let (editor, store, cx) = open_editor(cx, &url, auth);

    fetch(&editor, cx);

    let keys = cache_keys(&store);
    assert_eq!(keys.len(), 1, "the schema is cached once: {keys:?}");
    assert!(
        keys.iter().all(|key| !key.contains(TOKEN)),
        "the token never reaches the key: {keys:?}"
    );
}

#[gpui::test]
fn test_a_secret_too_short_to_mask_turns_the_schema_cache_off(cx: &mut TestAppContext) {
    let short = "x".repeat(MIN_SECRET_CHARS - 1);
    let url = format!("https://countries.example.test/graphql?pin={short}");
    let auth = Auth::Bearer {
        token: Some(short.clone()),
        extra: BTreeMap::new(),
    };
    let (editor, store, cx) = open_editor(cx, &url, auth);

    fetch(&editor, cx);

    assert_eq!(
        cache_keys(&store),
        Vec::<String>::new(),
        "nothing is cached when the key could carry the secret"
    );
}

#[gpui::test]
fn test_a_secret_too_short_to_mask_never_reads_a_cached_schema(cx: &mut TestAppContext) {
    let short = "x".repeat(MIN_SECRET_CHARS - 1);
    let url = format!("https://countries.example.test/graphql?pin={short}");
    let (editor, store, cx) = open_editor(cx, &url, Auth::None);
    // A row an earlier session wrote under the unmasked key.
    store
        .lock()
        .expect("the store is not poisoned")
        .graphql_schemas()
        .put(
            &url,
            &SecretValues::new(),
            COUNTRIES,
            time::OffsetDateTime::now_utc(),
        )
        .expect("the row writes");
    let mut scopes = ScopeStack::new();
    scopes.push(ScopeKind::Environment, vec![secret_variable("pin")]);
    scopes.set_local_value("pin", &short);
    editor.update(cx, |editor, cx| {
        editor.set_scopes(scopes, cx);
        editor.load_cached_schema(cx);
    });
    cx.run_until_parked();

    assert_eq!(
        editor.read_with(cx, |editor, _| editor.schema_status().clone()),
        SchemaStatus::None,
        "no cached schema is read for a request whose key cannot be masked"
    );
}
