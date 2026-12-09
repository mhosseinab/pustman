//! The `{{var}}` popover names the file its variable comes from (REQ-VAR-03), once the
//! wire has said which file each scope lives in.

use std::collections::BTreeMap;

use api_model::{HttpRequest, Variable, VariableKind};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::VARIABLE_HOVER_TARGET_SELECTOR;
use crate::RequestEditor;

const ENVIRONMENT_FILE: &str = "environments/development.environment.json";

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: "base_url".to_string(),
            value: Some("https://api.dev.example.test/v1".to_string()),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    scopes
}

fn hovered_texts(source_files: Vec<(ScopeKind, String)>, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = "{{base_url}}/orders".to_string();
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_variable_source_files(source_files, cx);
        });
    });
    draw_window(cx);
    hover_url(cx);
    texts(&editor, cx)
}

fn hover_url(cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(VARIABLE_HOVER_TARGET_SELECTOR)
        .expect("the URL field's hover wrapper paints");
    cx.simulate_mouse_move(
        point(bounds.left() + px(2.), bounds.top() + px(2.)),
        None::<MouseButton>,
        Modifiers::default(),
    );
    cx.run_until_parked();
    draw_window(cx);
}

fn texts(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Vec<String> {
    let hover = cx.read(|cx| editor.read(cx).url_bar().read(cx).hover().clone());
    cx.read(|cx| hover.read(cx).rendered_texts(cx))
}

#[gpui::test]
fn test_the_popover_names_the_file_the_variable_comes_from(cx: &mut TestAppContext) {
    let shown = hovered_texts(
        vec![
            (ScopeKind::Global, "pustman.json".to_string()),
            (ScopeKind::Environment, ENVIRONMENT_FILE.to_string()),
        ],
        cx,
    );

    assert!(
        shown.contains(&ENVIRONMENT_FILE.to_string()),
        "the environment's file is named: {shown:?}"
    );
    assert!(
        !shown.contains(&"pustman.json".to_string()),
        "only the winning scope's file: {shown:?}"
    );
}

#[gpui::test]
fn test_the_popover_names_no_file_before_the_wire_says_where_scopes_live(cx: &mut TestAppContext) {
    let shown = hovered_texts(Vec::new(), cx);

    assert!(
        !shown.iter().any(|text| text.ends_with(".json")),
        "no file line without source files: {shown:?}"
    );
    assert!(
        shown.contains(&"base_url".to_string()),
        "the popover is open: {shown:?}"
    );
}
