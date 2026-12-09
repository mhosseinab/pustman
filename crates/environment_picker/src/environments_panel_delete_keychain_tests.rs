//! Deleting an environment removes the keychain entries of all its variables.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use api_model::{Environment, ItemId, Variable, VariableKind};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use storage::LocalStore;
use workspace_store::{Item, ItemBody};

use super::delete_work;

const WORKSPACE_KEY: &str = "workspace-key";

#[test]
fn test_deleting_an_environment_removes_the_keychain_entry_of_a_variable_no_longer_secret() {
    let parent = tempfile::tempdir().expect("a temp dir");
    let root = parent.path().join("commerce");
    std::fs::create_dir_all(&root).expect("the workspace folder is created");
    std::fs::write(
        root.join("pustman.json"),
        serde_json::json!({
            "id": ItemId::new().to_string(),
            "name": "Commerce",
            "format_version": "1.0",
        })
        .to_string(),
    )
    .expect("pustman.json is written");
    let environment = Environment {
        id: ItemId::new(),
        name: "Staging".to_owned(),
        variables: vec![Variable {
            key: "was_secret".to_owned(),
            value: Some("plain".to_owned()),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
        extra: BTreeMap::new(),
    };
    workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Environment(environment.clone()),
            dir: PathBuf::from("environments"),
            path: None,
        },
    )
    .expect("the environment is written");
    let mut store = LocalStore::open_in_memory().expect("the store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let key = SecretKey::new(WORKSPACE_KEY, environment.id.to_string(), "was_secret")
        .expect("a valid key");
    secrets
        .set(&key, &SecretValue::new("secret-REDACTED-example"))
        .expect("a secret is stored");

    let deleted = delete_work(&root, WORKSPACE_KEY, environment.id, &store, Some(&secrets));

    assert!(deleted.problems.is_empty(), "{:?}", deleted.problems);
    assert!(
        secrets.get(&key).is_err(),
        "the stale keychain entry is gone"
    );
}
