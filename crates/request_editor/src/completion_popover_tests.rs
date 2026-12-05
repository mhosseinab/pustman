//! The generic completion popover: the `{{variable}}` source behaves as it did,
//! a custom source supplies its own rows and insert text, and the same popover works
//! over a multi-line `TextArea`.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Variable, VariableKind};
use gpui::{AppContext, Entity, Focusable, SharedString, TestAppContext, VisualTestContext};
use text_input::input::Undo;
use text_input::{TextArea, TextInput};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use crate::variable_autocomplete::{
    CompletionInsert, CompletionSource, CompletionTarget, CompletionTrigger, VariableAutocomplete,
    VariableSource,
};

fn variable(key: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: Some(String::from("value-REDACTED-example")),
        kind: VariableKind::Default,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn scopes() -> Arc<ScopeStack> {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![variable("host"), variable("api_key")],
    );
    Arc::new(scopes)
}

/// Completes GraphQL-ish field names after a `.`: a source unlike the variable one in
/// trigger, rows and insert text.
struct FieldSource;

impl CompletionSource for FieldSource {
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger> {
        let before = text.get(..caret)?;
        let start = before.rfind('.')? + 1;
        let query = before.get(start..)?;
        query
            .chars()
            .all(char::is_alphanumeric)
            .then(|| CompletionTrigger {
                query: query.to_string(),
                replace_range: start..caret,
            })
    }

    fn items(&self, query: &str) -> Vec<String> {
        ["country", "continent", "language"]
            .into_iter()
            .filter(|item| item.starts_with(query))
            .map(String::from)
            .collect()
    }

    fn accept_text(&self, item: &str, _text_after: &str) -> CompletionInsert {
        CompletionInsert {
            text: format!("{item} {{ }}"),
            consumed_after: 0,
        }
    }

    fn list_label(&self) -> SharedString {
        SharedString::new_static("Fields")
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
}

fn open_input(
    cx: &mut TestAppContext,
    source: Option<Box<dyn CompletionSource>>,
) -> (
    Entity<VariableAutocomplete>,
    Entity<TextInput>,
    &mut VisualTestContext,
) {
    init(cx);
    let mut input = None;
    let (popover, cx) = cx.add_window_view(|window, cx| {
        let field = cx.new(|cx| TextInput::new(window, cx));
        input = Some(field.clone());
        match source {
            Some(source) => VariableAutocomplete::with_source(
                CompletionTarget::Input(field),
                source,
                window,
                cx,
            ),
            None => VariableAutocomplete::new(field, window, cx),
        }
    });
    let input = input.expect("the window built the field");
    cx.update(|window, cx| {
        window.activate_window();
        popover.update(cx, |popover, cx| popover.set_scopes(scopes(), cx));
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    (popover, input, cx)
}

fn matches(popover: &Entity<VariableAutocomplete>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| popover.read(cx).matches().to_vec())
}

#[gpui::test]
fn variable_popover_behaviour_is_unchanged(cx: &mut TestAppContext) {
    let (popover, input, cx) = open_input(cx, None);

    cx.simulate_input("x {{");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        matches(&popover, cx),
        vec![String::from("api_key"), String::from("host")],
        "{{ lists every name in scope, by name"
    );
    assert!(cx.debug_bounds("completion-host").is_some());

    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let (text, caret) = cx.read(|cx| {
        let input = input.read(cx);
        (input.text(), input.selected_range().start)
    });
    assert_eq!(text, "x {{host}}", "Enter inserts the name closed with }}");
    assert_eq!(caret, text.len(), "the caret lands after the }}");
    assert!(!cx.read(|cx| popover.read(cx).is_open()));
}

#[gpui::test]
fn custom_source_items_and_insert_are_used(cx: &mut TestAppContext) {
    let (popover, input, cx) = open_input(cx, Some(Box::new(FieldSource)));

    cx.simulate_input("query.c");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        matches(&popover, cx),
        vec![String::from("country"), String::from("continent")],
        "the custom source's rows fill the popover"
    );
    assert!(cx.debug_bounds("completion-continent").is_some());

    cx.simulate_keystrokes("down tab");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| input.read(cx).text()),
        "query.continent { }",
        "Tab writes the custom source's insert text"
    );
}

#[gpui::test]
fn popover_works_on_a_text_area(cx: &mut TestAppContext) {
    init(cx);
    let mut area = None;
    let (popover, cx) = cx.add_window_view(|window, cx| {
        let field = cx.new(|cx| TextArea::new(window, cx));
        area = Some(field.clone());
        VariableAutocomplete::with_source(
            CompletionTarget::Area(field),
            Box::new(VariableSource::new(scopes())),
            window,
            cx,
        )
    });
    let area = area.expect("the window built the area");
    cx.update(|window, cx| {
        window.activate_window();
        let focus = area.focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);

    cx.simulate_input("line one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("{{h");
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        matches(&popover, cx),
        vec![String::from("host")],
        "{{ on a second line opens the popover in a text area"
    );
    assert!(cx.debug_bounds("completion-host").is_some());

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| area.read(cx).text()),
        "line one\n{{host}}",
        "Enter accepts the name instead of breaking the line"
    );
    assert!(!cx.read(|cx| popover.read(cx).is_open()));
}

#[gpui::test]
fn accepting_a_completion_is_one_undo_step(cx: &mut TestAppContext) {
    let (_popover, input, cx) = open_input(cx, None);
    cx.simulate_input("x {{");
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| input.read(cx).text()), "x {{host}}");
    cx.dispatch_action(Undo);
    assert_eq!(
        cx.read(|cx| input.read(cx).text()),
        "x {{",
        "one undo takes back exactly the accepted name in a field"
    );

    // The same in a text area, in a second window of the same app.
    let mut area = None;
    let (_area_popover, cx) = cx.add_window_view(|window, cx| {
        let field = cx.new(|cx| TextArea::new(window, cx));
        area = Some(field.clone());
        VariableAutocomplete::with_source(
            CompletionTarget::Area(field),
            Box::new(VariableSource::new(scopes())),
            window,
            cx,
        )
    });
    let area = area.expect("the window built the area");
    cx.update(|window, cx| {
        window.activate_window();
        let focus = area.focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    cx.simulate_input("{{h");
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| area.read(cx).text()), "{{host}}");
    cx.dispatch_action(Undo);
    assert_eq!(
        cx.read(|cx| area.read(cx).text()),
        "{{h",
        "one undo takes back exactly the accepted name in a text area"
    );
}
