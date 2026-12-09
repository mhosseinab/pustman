//! A name whose only row is disabled reads "is disabled in <scope>", not "is not
//! defined": it exists, a send just skips it. A name no scope holds keeps the old text.
//! Every value here is fake.

use api_model::{HttpRequest, Variable, VariableKind};
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::EntryState;
use crate::RequestEditor;

fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("token"),
            value: Some(String::from("fake-token-example")),
            kind: VariableKind::Default,
            enabled: false,
            description: None,
            extra: Default::default(),
        }],
    );
    scopes
}

fn request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://api.example.test/{{token}}?limit={{page_size}}");
    request
}

fn open(cx: &mut TestAppContext) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request(), window, cx));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_environment_name(Some(String::from("Development")), cx);
        })
    });
    draw_window(cx);
    (editor, cx)
}

fn message_of(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext, name: &str) -> String {
    editor.read_with(cx, |editor, _| {
        match editor
            .variable_line()
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.state.clone())
        {
            Some(EntryState::Unresolved { message, .. }) => message,
            other => panic!("{name} is unresolved on the line, got {other:?}"),
        }
    })
}

#[gpui::test]
fn test_a_variable_on_a_disabled_row_says_it_is_disabled(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    assert_eq!(
        message_of(&editor, cx, "token"),
        "is disabled in Development."
    );
}

#[gpui::test]
fn test_a_truly_undefined_variable_still_says_not_defined(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    assert_eq!(
        message_of(&editor, cx, "page_size"),
        "is not defined in Development."
    );
}
