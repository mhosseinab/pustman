//! The New Workspace form as boards 25:2938 and 25:3325 draw it: the not-empty target
//! says only what is wrong (its path is shown above it), and the already-a-workspace
//! banner sits at the top of the form, above the Name field.

use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext};
use pustman_actions::workspace::CreateWorkspace;
use storage::LocalStore;
use ui::prelude::FormField;
use ui::test_support::{draw_window, init_test};

use super::{
    NAME_FIELD, NewWorkspaceForm, OPEN_INSTEAD_BUTTON_SELECTOR, TARGET_NOT_EMPTY, WORKSPACE_FILE,
};
use crate::workspace_open::WorkspaceOpen;
use crate::{Workspace, init};

fn form_window(cx: &mut TestAppContext) -> (Entity<NewWorkspaceForm>, &mut VisualTestContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        init(cx);
        WorkspaceOpen::install_local_store(Arc::new(Mutex::new(store)), cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.dispatch_action(CreateWorkspace);
    cx.run_until_parked();
    let form = cx
        .read(|cx| {
            workspace
                .read(cx)
                .modal_layer()
                .active_modal::<NewWorkspaceForm>()
        })
        .expect("CreateWorkspace opens the form");
    (form, cx)
}

fn fill(form: &Entity<NewWorkspaceForm>, name: &str, location: &str, cx: &mut VisualTestContext) {
    cx.update(|_window, cx| {
        let (name_input, location_input) = {
            let form = form.read(cx);
            (form.name.clone(), form.location.clone())
        };
        name_input.update(cx, |input, cx| input.set_text(name, cx));
        location_input.update(cx, |input, cx| input.set_text(location, cx));
    });
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_a_non_empty_target_says_only_that_it_is_not_empty(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let taken = directory.path().join("notes");
    std::fs::create_dir(&taken).expect("the folder is created");
    std::fs::write(taken.join("todo.txt"), b"mine").expect("its file is written");
    let (form, cx) = form_window(cx);

    fill(&form, "Notes", &directory.path().to_string_lossy(), cx);

    let error = cx.read(|cx| form.read(cx).target_error(cx));
    assert_eq!(error.as_deref(), Some(TARGET_NOT_EMPTY));
    assert!(
        !cx.read(|cx| form.read(cx).can_create(cx)),
        "Create stays off"
    );
}

#[gpui::test]
fn test_the_already_a_workspace_banner_sits_above_the_name_field(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let existing = directory.path().join("commerce-api");
    std::fs::create_dir(&existing).expect("the folder is created");
    std::fs::write(existing.join(WORKSPACE_FILE), b"{}").expect("the workspace file is written");
    let (form, cx) = form_window(cx);

    fill(
        &form,
        "Commerce API",
        &directory.path().to_string_lossy(),
        cx,
    );

    let open_instead = cx
        .debug_bounds(OPEN_INSTEAD_BUTTON_SELECTOR)
        .expect("Open it instead is offered");
    let name_box = cx
        .debug_bounds(String::leak(FormField::box_selector(NAME_FIELD)))
        .expect("the Name box is drawn");
    assert!(
        open_instead.bottom() <= name_box.top(),
        "the banner row is above the Name field"
    );
}
