//! The open-time notice keeps every reason at once: a scope that cannot be re-read and
//! local values that cannot be read are both named.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use api_model::{Environment, ItemId};
use storage::LocalStore;
use workspace_store::{Item, ItemBody};

use super::{EditTarget, read_scope};

#[test]
fn test_a_blocked_save_notice_still_names_the_local_values_read_failure() {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    // The captured item has a file that is not on disk: saving is blocked.
    let environment = Environment {
        id: ItemId::new(),
        name: "Staging".to_string(),
        variables: Vec::new(),
        extra: BTreeMap::new(),
    };
    let captured = EditTarget::new(Item {
        body: ItemBody::Environment(environment),
        dir: PathBuf::from("environments"),
        path: Some(PathBuf::from("environments/staging.environment.json")),
    })
    .expect("an environment is editable");
    let mut store = LocalStore::open(root.path().join("local.db")).expect("the store opens");
    store.migrate().expect("the schema migrates");
    let store = Mutex::new(store);
    // A task that failed while holding the store leaves it poisoned: the read fails.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _guard = store.lock();
                panic!("a task fails while holding the local store");
            })
            .join()
            .expect_err("the task panics");
    });

    let opened = read_scope(
        root.path(),
        &captured,
        "workspace-a",
        Vec::new(),
        &store,
        None,
    );

    assert!(opened.save_blocked);
    let notice = opened.notice.expect("the editor opens with a notice");
    assert!(
        notice.contains("Saving is disabled"),
        "the blocked save is explained: {notice}"
    );
    assert!(
        notice.contains("The local values could not be read"),
        "the local values failure is not hidden: {notice}"
    );
}

#[test]
fn test_a_never_written_item_whose_re_read_fails_cannot_be_saved() {
    let root = tempfile::tempdir().expect("the workspace folder opens");
    // No pustman.json: the workspace itself cannot be read.
    let captured = EditTarget::new(Item {
        body: ItemBody::Environment(Environment {
            id: ItemId::new(),
            name: "Staging".to_string(),
            variables: Vec::new(),
            extra: BTreeMap::new(),
        }),
        dir: PathBuf::from("environments"),
        path: None,
    })
    .expect("an environment is editable");
    let mut store = LocalStore::open(root.path().join("local.db")).expect("the store opens");
    store.migrate().expect("the schema migrates");

    let opened = read_scope(
        root.path(),
        &captured,
        "workspace-a",
        Vec::new(),
        &Mutex::new(store),
        None,
    );

    assert!(opened.save_blocked, "no staleness check could run");
}
