use crate::{MemorySecretStore, SecretError, SecretKey, SecretStore, SecretValue};

fn key() -> SecretKey {
    SecretKey::new("workspace-a", "staging", "api_key").expect("a valid key")
}

#[test]
fn test_remove_answers_true_for_a_stored_secret_and_leaves_nothing_behind() {
    let store = MemorySecretStore::new();
    store
        .set(&key(), &SecretValue::new("token-REDACTED-example"))
        .expect("the fixture secret is stored");

    assert!(store.remove(&key()).expect("the remove succeeds"));
    assert!(matches!(
        store.get(&key()),
        Err(SecretError::NotFound { .. })
    ));
}

#[test]
fn test_remove_answers_false_when_nothing_was_stored() {
    let store = MemorySecretStore::new();

    assert!(!store.remove(&key()).expect("the remove succeeds"));
}
