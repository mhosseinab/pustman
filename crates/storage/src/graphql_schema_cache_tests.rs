use crate::LocalStore;
use api_model::SecretValues;
use time::OffsetDateTime;

fn store() -> LocalStore {
    let mut store = LocalStore::open_in_memory().unwrap();
    store.migrate().unwrap();
    store
}

fn at(millis: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).unwrap()
}

#[test]
fn cached_schema_round_trips_by_url() {
    let store = store();
    let secrets = SecretValues::new();
    let url = "https://api.example.test/graphql";
    let json = r#"{"data":{"__schema":{"queryType":{"name":"Query"}}}}"#;
    store
        .graphql_schemas()
        .put(url, &secrets, json, at(1_700_000_000_123))
        .unwrap();

    let cached = store.graphql_schemas().get(url, &secrets).unwrap().unwrap();
    assert_eq!(cached.introspection_json, json);
    assert_eq!(cached.fetched_at, at(1_700_000_000_123));
    assert_eq!(cached.url, url);
    assert!(
        store
            .graphql_schemas()
            .get("https://other.example.test/graphql", &secrets)
            .unwrap()
            .is_none()
    );
}

#[test]
fn url_secret_query_values_are_not_in_the_key() {
    let store = store();
    let secrets = SecretValues::from_values(["token-REDACTED-example"]);
    let url = "https://user:password-REDACTED-example@api.example.test/graphql?api_key=token-REDACTED-example";
    store
        .graphql_schemas()
        .put(url, &secrets, "{}", at(1))
        .unwrap();

    let keys = store.kv().list().unwrap();
    assert_eq!(keys.len(), 1);
    let key = &keys[0].key;
    assert!(key.starts_with(crate::GRAPHQL_SCHEMA_KEY_PREFIX));
    assert!(!key.contains("token-REDACTED-example"), "{key}");
    assert!(!key.contains("password-REDACTED-example"), "{key}");
    assert!(key.contains("api.example.test/graphql"), "{key}");
    assert!(
        store
            .graphql_schemas()
            .get(url, &secrets)
            .unwrap()
            .is_some()
    );
}

#[test]
fn second_put_replaces_and_updates_fetched_at() {
    let store = store();
    let secrets = SecretValues::new();
    let url = "https://api.example.test/graphql";
    let repo = store.graphql_schemas();
    repo.put(url, &secrets, r#"{"v":1}"#, at(1_000)).unwrap();
    repo.put(url, &secrets, r#"{"v":2}"#, at(2_000)).unwrap();

    let cached = repo.get(url, &secrets).unwrap().unwrap();
    assert_eq!(cached.introspection_json, r#"{"v":2}"#);
    assert_eq!(cached.fetched_at, at(2_000));
    assert_eq!(store.kv().list().unwrap().len(), 1);
}
