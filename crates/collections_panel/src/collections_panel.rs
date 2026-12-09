//! `collections_panel` — the left-dock Collections panel (PRD REQ-UI-01): the open
//! workspace's collections, folders and requests as a virtualized tree (REQ-NFR-02's
//! 10,000-request tree at 60 fps). The rows come from `workspace_store`'s
//! [`WorkspaceSnapshot`] and follow the `order` arrays their parents store them in
//! (REQ-WSP-01).
//!
//! Two doors in:
//! - [`tree`] — the [`CollectionsTree`] panel and the rows it draws.
//! - [`init`] — the app-level wiring this crate owns: every workspace window gets the
//!   panel in its left dock.

pub mod crud;
pub mod export;
pub mod external;
pub mod import;
pub mod import_environment;
pub mod navigation;
pub mod new_collection_form;
pub mod problems;
pub mod reorder;
pub mod save_to_collection;
pub mod tree;

pub use tree::{CollectionsTree, PANEL_ID, TreeRow};

// The tree's merge-artifact tests live in their own file beside `tree.rs` and are wired
// here rather than inside `tree::`, so the `tree::` test filter keeps selecting only
// the tree's own tests.
#[cfg(test)]
#[path = "tree_orphan_children_tests.rs"]
mod tree_orphan_children_tests;
#[cfg(test)]
#[path = "tree_orphans_tests.rs"]
mod tree_orphans_tests;

#[cfg(test)]
#[path = "tree_unclaimed_tests.rs"]
mod tree_unclaimed_tests;

// The CRUD write-integrity tests are wired here too, for the same reason:
// outside `crud::`, so the `crud::` test filter keeps selecting only its own tests.
#[cfg(test)]
#[path = "crud_integrity_tests.rs"]
mod crud_integrity_tests;

// And the queue's fresh-state tests, same shape again.
#[cfg(test)]
#[path = "crud_queue_tests.rs"]
mod crud_queue_tests;

// The cleanup-at-the-edges tests, same shape again.
#[cfg(test)]
#[path = "crud_cleanup_tests.rs"]
mod crud_cleanup_tests;

// The move-integrity tests, same shape again: outside `reorder::`.
#[cfg(test)]
#[path = "reorder_move_tests.rs"]
mod reorder_move_tests;

// And the feed's lifecycle tests, same shape again: outside `external::`,
// so the `external::` test filter keeps selecting only its own tests.
#[cfg(test)]
#[path = "external_lifecycle_tests.rs"]
mod external_lifecycle_tests;
#[cfg(test)]
#[path = "external_toast_rearm_tests.rs"]
mod external_toast_rearm_tests;

// The external feed's edit, delete, late-tree and folder-switch tests: outside
// `external::` for the same reason as the lifecycle tests.
#[cfg(test)]
#[path = "external_feed_tests.rs"]
mod external_feed_tests;

// The hostile-import tests live beside `import.rs`'s own but outside the
// `import::` module, so the `import::` filter keeps selecting only its own tests.
#[cfg(test)]
#[path = "import_hostile_tests.rs"]
mod import_hostile_tests;

// The export's dropped-content and credential tests are wired here too:
// outside `export::`, so the `export::` test filter keeps selecting only its own tests.
#[cfg(test)]
#[path = "export_skipped_tests.rs"]
mod export_skipped_tests;

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui::{App, AppContext, Global, Subscription};
use workspace::Workspace;
use workspace_store::WorkspaceSnapshot;

/// The app-wide registration: started once, and kept alive for as long as the app so the
/// workspace observer does not stop firing.
#[derive(Default)]
struct PanelWiring {
    started: bool,
    _subscriptions: Vec<Subscription>,
}

impl Global for PanelWiring {}

/// Give every workspace window the Collections panel in its left dock (REQ-UI-01).
///
/// The panel is registered when the workspace appears — deferred like
/// `history_panel`'s wire in `pustman`, because a workspace is created inside its
/// window's own update and the dock registration must not run on that stack.
pub fn init(cx: &mut App) {
    if cx.default_global::<PanelWiring>().started {
        return;
    }
    cx.default_global::<PanelWiring>().started = true;
    let subscription = cx.observe_new::<Workspace>(|_workspace, _window, cx| {
        let workspace = cx.entity();
        cx.defer(move |cx| {
            let registered = cx.with_window(workspace.entity_id(), |window, cx| {
                let panel =
                    cx.new(|cx| CollectionsTree::new_in_window(empty_snapshot(), window, cx));
                // The Environments view registers right after the tree, so the
                // rail reads Collections, Environments, History in every window.
                let environments = cx.new(|cx| {
                    environment_picker::EnvironmentsPanel::new(workspace.downgrade(), cx)
                });
                workspace.update(cx, |workspace, cx| {
                    workspace.register_panel(panel, window, cx);
                    workspace.register_panel(environments, window, cx);
                });
            });
            if registered.is_none() {
                // Handled: the window closed between its workspace's creation and this
                // callback; there is no dock left to register the panel in.
            }
        });
    });
    cx.default_global::<PanelWiring>()
        ._subscriptions
        .push(subscription);
    navigation::init(cx);
    crud::init(cx);
    import::init(cx);
    import_environment::init(cx);
    reorder::init(cx);
    external::init(cx);
    new_collection_form::init(cx);
    save_to_collection::init(cx);
}

/// The tree's content before a workspace is open (`workspace_open`): nothing to
/// show, so the panel draws its empty state until a snapshot arrives.
fn empty_snapshot() -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        root: PathBuf::new(),
        items: BTreeMap::new(),
        problems: Vec::new(),
        read_only: false,
    }
}
