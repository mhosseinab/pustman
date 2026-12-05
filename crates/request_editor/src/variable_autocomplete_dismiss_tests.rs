//! The `{{variable}}` completion popover goes away when the user clicks elsewhere.

use api_model::{HttpRequest, Variable, VariableKind};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use std::collections::BTreeMap;
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use crate::RequestEditor;

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("host"),
            value: Some(String::from("example.test")),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    scopes
}

fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://");
    request
}

fn popover_open(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| {
        editor.read_with(cx, |editor, cx| {
            editor.url_bar().read(cx).autocomplete().read(cx).is_open()
        })
    })
}

#[gpui::test]
fn test_variable_autocomplete_closes_on_click_outside(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request(), window, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.set_scopes(scopes(), cx));
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    cx.simulate_input("{{");
    cx.run_until_parked();
    draw_window(cx);
    assert!(popover_open(&editor, cx), "typing {{ opens the popover");

    let window_size = cx.update(|window, _| window.viewport_size());
    cx.simulate_click(
        point(window_size.width - px(4.), window_size.height - px(4.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    draw_window(cx);

    assert!(
        !popover_open(&editor, cx),
        "a click outside the popover closes it"
    );
}
