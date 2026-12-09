//! The two refusals a folder can meet: creating a workspace never overwrites a
//! `pustman.json` already there, and opening a folder without one tells the user it is
//! not a workspace.

use gpui::TestAppContext;
use pustman_actions::workspace::OpenWorkspace;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};

use super::{CreateWorkspaceError, OpenWorkspaceError, create_workspace, open_workspace};
use crate::{Workspace, init};

#[test]
fn creating_a_workspace_refuses_to_overwrite_an_existing_pustman_json() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path();
    let existing = br#"{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","name":"Theirs","format_version":"1.0"}"#;
    std::fs::write(root.join("pustman.json"), existing).expect("the existing file is written");

    let result = create_workspace(root, "Mine");

    assert!(
        matches!(result, Err(CreateWorkspaceError::AlreadyAWorkspace(_))),
        "creating over an existing workspace is refused: {:?}",
        result.err()
    );
    assert_eq!(
        std::fs::read(root.join("pustman.json")).expect("the file still reads"),
        existing,
        "the existing workspace file is untouched"
    );
}

#[test]
fn opening_a_folder_without_pustman_json_is_not_a_workspace() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");

    let result = open_workspace(directory.path());

    assert!(
        matches!(result, Err(OpenWorkspaceError::NotAWorkspace(_))),
        "an empty folder is not a workspace: {:?}",
        result.err()
    );
}

#[gpui::test]
fn opening_a_folder_that_is_not_a_workspace_shows_a_toast(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    cx.update(init_test);
    cx.update(init);
    let (_workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());

    cx.dispatch_action(OpenWorkspace);
    cx.run_until_parked();
    cx.simulate_path_prompt_response({
        let root = root.clone();
        move |_| Some(vec![root])
    });
    cx.run_until_parked();
    draw_window(cx);

    let message = OpenWorkspaceError::NotAWorkspace(root).to_string();
    assert!(
        cx.debug_bounds(toast_message_selector(&message).leak())
            .is_some(),
        "the user is told the folder is not a workspace"
    );
}
