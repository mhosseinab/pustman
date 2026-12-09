//! Ctrl-S on a request whose auth holds a typed-in secret: the save asks first, Cancel
//! writes nothing and keeps the value, "Save anyway" writes the file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use api_model::{Auth, HttpRequest, Request};
use gpui::{Entity, Modifiers, OperatingSystem, TestAppContext, VisualTestContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::{Item, Workspace};
use workspace_store::ItemBody;

use super::{RequestFile, install};
use crate::RequestEditor;
use crate::literal_secret_confirm::{
    LITERAL_SECRET_CANCEL_SELECTOR, LITERAL_SECRET_CONFIRM_SELECTOR, LITERAL_SECRET_SAVE_SELECTOR,
    has_typed_in_secret,
};

/// An obviously fake token, so secret scanners and reviewers do not trip on it.
const FAKE_TOKEN: &str = "token-REDACTED-example";

fn request_with_token(token: &str) -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.name = String::from("Get pets");
    request.url = String::from("https://example.com/ping");
    request.auth = Auth::Bearer {
        token: Some(token.to_owned()),
        extra: BTreeMap::new(),
    };
    request
}

/// One request as it is on disk (`on_disk` token) and as the tab opens it (`opened`
/// token): the same id, so the save finds its file.
fn same_request(on_disk: &str, opened: &str) -> (HttpRequest, HttpRequest) {
    let placed = request_with_token(on_disk);
    let mut tab = placed.clone();
    tab.auth = Auth::Bearer {
        token: Some(opened.to_owned()),
        extra: BTreeMap::new(),
    };
    (placed, tab)
}

fn place_request(root: &Path, request: &HttpRequest) -> RequestFile {
    let item = workspace_store::Item {
        body: ItemBody::Request(Request::Http(request.clone())),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let written = workspace_store::save_item(root, &item).expect("the fixture request saves");
    RequestFile {
        root: root.to_path_buf(),
        item: workspace_store::Item {
            path: Some(written),
            ..item
        },
    }
}

fn open_editor(
    cx: &mut TestAppContext,
    request: HttpRequest,
    file: RequestFile,
) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        install(vec![file], cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| RequestEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    (editor, cx)
}

fn press_save_after_an_edit(cx: &mut VisualTestContext) {
    let os = cx.read(|cx| cx.platform_info().os);
    cx.simulate_keystrokes("end");
    cx.simulate_input("/v2");
    cx.run_until_parked();
    cx.simulate_keystrokes(if os == OperatingSystem::Mac {
        "cmd-s"
    } else {
        "ctrl-s"
    });
    cx.run_until_parked();
    draw_window(cx);
}

fn shown(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(selector).is_some()
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(selector) else {
        panic!("{selector} must be on screen");
    };
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn file_text(file: &RequestFile) -> String {
    let path = file
        .root
        .join(file.item.path.clone().expect("the fixture has a file"));
    std::fs::read_to_string(path).expect("the request file reads")
}

#[gpui::test]
fn test_saving_a_typed_in_bearer_token_asks_and_cancel_writes_nothing(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let (placed, opened) = same_request("{{token}}", FAKE_TOKEN);
    let file = place_request(directory.path(), &placed);
    let (editor, cx) = open_editor(cx, opened, file.clone());

    press_save_after_an_edit(cx);
    assert!(
        shown(LITERAL_SECRET_CONFIRM_SELECTOR, cx),
        "the save asks first"
    );
    assert!(
        !file_text(&file).contains(FAKE_TOKEN),
        "nothing is written while it asks"
    );

    click(LITERAL_SECRET_CANCEL_SELECTOR, cx);
    assert!(!shown(LITERAL_SECRET_CONFIRM_SELECTOR, cx));
    assert!(
        !file_text(&file).contains(FAKE_TOKEN),
        "Cancel writes nothing"
    );
    assert!(cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))));
    let kept = cx.read(|cx| editor.read_with(cx, |editor, _| editor.draft().auth.clone()));
    assert_eq!(
        kept,
        Auth::Bearer {
            token: Some(FAKE_TOKEN.to_owned()),
            extra: BTreeMap::new(),
        },
        "the user's value stays in the draft"
    );
}

#[gpui::test]
fn test_save_anyway_writes_the_typed_in_secret(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let (placed, opened) = same_request("{{token}}", FAKE_TOKEN);
    let file = place_request(directory.path(), &placed);
    let (editor, cx) = open_editor(cx, opened, file.clone());

    press_save_after_an_edit(cx);
    click(LITERAL_SECRET_SAVE_SELECTOR, cx);
    assert!(file_text(&file).contains(FAKE_TOKEN));
    assert!(!cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))));
}

#[gpui::test]
fn test_saving_a_referenced_token_does_not_ask(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let (placed, opened) = same_request("{{token}}", "{{token}}");
    let file = place_request(directory.path(), &placed);
    let (editor, cx) = open_editor(cx, opened, file.clone());

    press_save_after_an_edit(cx);
    assert!(!shown(LITERAL_SECRET_CONFIRM_SELECTOR, cx));
    let text = file_text(&file);
    assert!(text.contains("/v2"), "{text}");
    assert!(!cx.read(|cx| editor.read_with(cx, |editor, cx| editor.is_dirty(cx))));
}

#[test]
fn test_only_literal_credential_text_counts_as_a_typed_in_secret() {
    let basic = |password: &str| {
        let mut request = crate::new_request::fresh_request();
        request.auth = Auth::Basic {
            username: Some(String::from("alice")),
            password: Some(password.to_owned()),
            extra: BTreeMap::new(),
        };
        Request::Http(request)
    };
    assert!(has_typed_in_secret(&basic("hunter2-REDACTED-example")));
    assert!(has_typed_in_secret(&basic("prefix-{{password}}")));
    assert!(!has_typed_in_secret(&basic("{{password}}")));
    assert!(!has_typed_in_secret(&basic("")));
    assert!(!has_typed_in_secret(&Request::Http(
        crate::new_request::fresh_request()
    )));
}
