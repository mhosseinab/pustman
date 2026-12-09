use secrets::SecretKey;

use super::StoredSecrets;

fn key(variable_key: &str) -> SecretKey {
    SecretKey::new("workspace-a", "staging", variable_key).expect("a valid key")
}

#[test]
fn test_a_set_and_removal_of_the_same_key_reports_no_change() {
    let stored = StoredSecrets::default();

    let changed = stored.apply_writes([(key("api_key"), true), (key("api_key"), false)]);

    assert!(!changed);
    assert!(!stored.contains(&key("api_key")));
}

#[test]
fn test_the_last_write_of_a_key_decides_what_is_stored() {
    let stored = StoredSecrets::default();

    let changed = stored.apply_writes([(key("api_key"), false), (key("api_key"), true)]);

    assert!(changed);
    assert!(stored.contains(&key("api_key")));
}
