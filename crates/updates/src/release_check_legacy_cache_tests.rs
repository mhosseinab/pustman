use semver::Version;
use storage::LocalStore;

use super::*;

/// A release as builds before the Download button opened the project site stored it.
const LEGACY_RELEASE: &str = r#"{"version":"99.0.0","html_url":"https://github.com/mhosseinab/pustman/releases/tag/v99.0.0","notes_markdown":"Notes","published_at":null}"#;

#[test]
fn test_cache_written_with_html_url_still_loads() {
    let mut store = LocalStore::open_in_memory().unwrap_or_else(|error| panic!("store: {error}"));
    store
        .migrate()
        .unwrap_or_else(|error| panic!("migrate: {error}"));
    let kv = store.kv();
    kv.insert(KV_RESULT, &format!(r#"{{"Available":{LEGACY_RELEASE}}}"#))
        .unwrap_or_else(|error| panic!("insert result: {error}"));
    kv.insert(
        KV_CANDIDATES,
        &format!(r#"[{{"release":{LEGACY_RELEASE},"prerelease":false}}]"#),
    )
    .unwrap_or_else(|error| panic!("insert candidates: {error}"));

    let state = load_state(&store).unwrap_or_else(|error| panic!("load: {error}"));

    let expected = Release {
        version: Version::new(99, 0, 0),
        notes_markdown: "Notes".to_string(),
        published_at: None,
    };
    assert_eq!(state.result, Some(CheckResult::Available(expected.clone())));
    assert_eq!(
        state.candidates,
        Some(vec![Candidate {
            release: expected,
            prerelease: false,
        }])
    );
}
