//! `workspace::Save` pressed while the keyboard is on the tab strip saves the request
//! tab the strip shows as active.

use std::path::PathBuf;

use api_model::Request;
use gpui::{ElementId, Modifiers, OperatingSystem, TestAppContext};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};
use workspace::{Item, Workspace};
use workspace_store::ItemBody;

use super::{RequestFile, install};
use crate::RequestEditor;

#[gpui::test]
fn test_ctrl_s_on_the_focused_tab_strip_saves_the_active_request(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let mut request = crate::new_request::fresh_request();
    request.name = String::from("Get pets");
    request.url = String::from("https://example.com/ping");
    let item = workspace_store::Item {
        body: ItemBody::Request(Request::Http(request.clone())),
        dir: PathBuf::from("collections"),
        path: None,
    };
    let written =
        workspace_store::save_item(directory.path(), &item).expect("the fixture request saves");
    let file = RequestFile {
        root: directory.path().to_path_buf(),
        item: workspace_store::Item {
            path: Some(written.clone()),
            ..item
        },
    };

    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        install([file], cx);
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
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)));
    draw_window(cx);

    cx.simulate_keystrokes("end");
    cx.simulate_input("/v2");
    cx.run_until_parked();
    let edited = cx.read(|cx| editor.read(cx).draft().url.clone());

    // The user clicks the request's tab: the keyboard moves to the tab strip.
    let tab = ElementId::from(("pane-tab", editor.entity_id())).to_string();
    let bounds = cx
        .debug_bounds(tab.leak())
        .expect("the request's tab is drawn");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.update(|window, cx| workspace
            .read(cx)
            .center_pane()
            .read(cx)
            .tab_strip_focused(window, cx)),
        "clicking the tab puts the keyboard on the tab strip"
    );

    let os = cx.read(|cx| cx.platform_info().os);
    cx.simulate_keystrokes(if os == OperatingSystem::Mac {
        "cmd-s"
    } else {
        "ctrl-s"
    });
    cx.run_until_parked();

    let on_disk = std::fs::read_to_string(directory.path().join(&written))
        .expect("the request's file is there");
    let Request::Http(saved) =
        serde_json::from_str::<Request>(&on_disk).expect("the file is the request's JSON")
    else {
        panic!("the file holds an HTTP request");
    };
    assert_eq!(saved.url, edited, "the save writes the edited request");
    assert!(
        !cx.read(|cx| editor.read(cx).is_dirty(cx)),
        "the save clears the dirty dot"
    );
}
