//! Rolling back a write to a key that had no value restores the absence by deleting the
//! new entry. When that delete fails, the key is reported as not restored — the caller
//! tells the user it may still hold the new value — and the other keys still roll back.

use std::sync::Arc;

use secrets::{MemorySecretStore, SecretError, SecretKey, SecretStore, SecretValue};

use super::{AppliedChange, SecretChange, rollback};

const WORKSPACE_ID: &str = "workspace-a";
const SCOPE_ID: &str = "staging";

/// A keychain whose deletes fail and whose other calls go to memory.
struct DeleteRefusingKeychain {
    inner: MemorySecretStore,
}

impl SecretStore for DeleteRefusingKeychain {
    fn get(&self, key: &SecretKey) -> Result<SecretValue, SecretError> {
        self.inner.get(key)
    }

    fn set(&self, key: &SecretKey, value: &SecretValue) -> Result<(), SecretError> {
        self.inner.set(key, value)
    }

    fn delete(&self, _key: &SecretKey) -> Result<(), SecretError> {
        Err(SecretError::BackendUnavailable {
            reason: "the test keychain refuses this delete".to_string(),
        })
    }
}

fn key(variable: &str) -> SecretKey {
    SecretKey::new(WORKSPACE_ID, SCOPE_ID, variable).expect("a valid key")
}

#[test]
fn a_failed_restore_by_delete_is_reported_and_the_other_keys_still_roll_back() {
    let inner = MemorySecretStore::new();
    inner
        .set(&key("existing"), &SecretValue::new("token-REDACTED-old"))
        .expect("the fixture secret is seeded");
    let store: Arc<dyn SecretStore> = Arc::new(DeleteRefusingKeychain { inner });

    let fresh = SecretChange::set(WORKSPACE_ID, SCOPE_ID, "fresh", "token-REDACTED-new")
        .expect("a valid change");
    let replaced = SecretChange::set(WORKSPACE_ID, SCOPE_ID, "existing", "token-REDACTED-newer")
        .expect("a valid change");
    let applied = vec![
        AppliedChange::apply(&fresh, &store).expect("the first write lands"),
        AppliedChange::apply(&replaced, &store).expect("the second write lands"),
    ];

    let unrestored = rollback(&store, &applied);

    assert_eq!(
        unrestored,
        vec![key("fresh")],
        "only the key whose restore-by-delete failed is reported"
    );
    assert_eq!(
        store
            .get(&key("existing"))
            .expect("the replaced key reads")
            .expose(),
        "token-REDACTED-old",
        "the key with a previous value was put back"
    );
}
