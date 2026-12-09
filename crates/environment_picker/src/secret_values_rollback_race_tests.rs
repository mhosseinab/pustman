//! A rollback restores only entries that still hold what this save wrote: another
//! window's save landing in between keeps its value.

use std::sync::Arc;

use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};

use super::{AppliedChange, SecretChange, rollback};

const WORKSPACE_ID: &str = "workspace-a";
const SCOPE_ID: &str = "staging";

fn key(variable_key: &str) -> SecretKey {
    SecretKey::new(WORKSPACE_ID, SCOPE_ID, variable_key).expect("a valid key")
}

fn stored(store: &Arc<dyn SecretStore>, variable_key: &str) -> Option<String> {
    store
        .get(&key(variable_key))
        .ok()
        .map(|value| value.expose().to_string())
}

#[test]
fn test_rollback_keeps_a_value_another_save_wrote_after_this_one() {
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    store
        .set(&key("api_key"), &SecretValue::new("token-REDACTED-old"))
        .expect("the fixture secret is seeded");
    let change = SecretChange::set(WORKSPACE_ID, SCOPE_ID, "api_key", "token-REDACTED-mine")
        .expect("a valid change");
    let applied = vec![AppliedChange::apply(&change, &store).expect("the write lands")];

    store
        .set(&key("api_key"), &SecretValue::new("token-REDACTED-theirs"))
        .expect("the other window's save lands");
    let unrestored = rollback(&store, &applied);

    assert!(unrestored.is_empty(), "nothing failed to restore");
    assert_eq!(
        stored(&store, "api_key").as_deref(),
        Some("token-REDACTED-theirs")
    );
}

#[test]
fn test_rollback_keeps_an_entry_another_save_created_after_this_one_removed_it() {
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    store
        .set(&key("api_key"), &SecretValue::new("token-REDACTED-old"))
        .expect("the fixture secret is seeded");
    let change = SecretChange::remove(WORKSPACE_ID, SCOPE_ID, "api_key").expect("a valid change");
    let applied = vec![AppliedChange::apply(&change, &store).expect("the removal lands")];

    store
        .set(&key("api_key"), &SecretValue::new("token-REDACTED-theirs"))
        .expect("the other window's save lands");
    rollback(&store, &applied);

    assert_eq!(
        stored(&store, "api_key").as_deref(),
        Some("token-REDACTED-theirs")
    );
}

#[test]
fn test_rollback_restores_the_previous_value_when_nothing_wrote_in_between() {
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    store
        .set(&key("api_key"), &SecretValue::new("token-REDACTED-old"))
        .expect("the fixture secret is seeded");
    let change = SecretChange::set(WORKSPACE_ID, SCOPE_ID, "api_key", "token-REDACTED-mine")
        .expect("a valid change");
    let applied = vec![AppliedChange::apply(&change, &store).expect("the write lands")];

    let unrestored = rollback(&store, &applied);

    assert!(unrestored.is_empty());
    assert_eq!(
        stored(&store, "api_key").as_deref(),
        Some("token-REDACTED-old")
    );
}
