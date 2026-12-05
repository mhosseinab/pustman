//! The completion popover over a text area: it opens under the caret's
//! line, and accepting a name that prefixes another does not reopen the list.

use gpui::{AppContext, Entity, Focusable, SharedString, TestAppContext, VisualTestContext};
use text_input::TextArea;
use ui::test_support::{draw_window, init_test};

use crate::variable_autocomplete::{
    COMPLETION_POPOVER_SELECTOR, CompletionInsert, CompletionSource, CompletionTarget,
    CompletionTrigger, VariableAutocomplete,
};

/// Completes the identifier at the caret from a list where one name prefixes another.
struct NameSource;

impl CompletionSource for NameSource {
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger> {
        let before = text.get(..caret)?;
        let start = before
            .rfind(|character: char| !character.is_alphanumeric())
            .map_or(0, |index| index + 1);
        let query = before.get(start..)?;
        (!query.is_empty()).then(|| CompletionTrigger {
            query: query.to_string(),
            replace_range: start..caret,
        })
    }

    fn items(&self, query: &str) -> Vec<String> {
        ["continent", "continents", "country"]
            .into_iter()
            .filter(|item| item.starts_with(query))
            .map(String::from)
            .collect()
    }

    fn accept_text(&self, item: &str, _text_after: &str) -> CompletionInsert {
        CompletionInsert {
            text: item.to_string(),
            consumed_after: 0,
        }
    }

    fn list_label(&self) -> SharedString {
        SharedString::new_static("Names")
    }
}

fn open_area(
    cx: &mut TestAppContext,
) -> (
    Entity<VariableAutocomplete>,
    Entity<TextArea>,
    &mut VisualTestContext,
) {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut area = None;
    let (popover, cx) = cx.add_window_view(|window, cx| {
        let field = cx.new(|cx| TextArea::new(window, cx));
        area = Some(field.clone());
        VariableAutocomplete::with_source(
            CompletionTarget::Area(field),
            Box::new(NameSource),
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
    (popover, area, cx)
}

#[gpui::test]
fn popover_opens_under_the_caret_line(cx: &mut TestAppContext) {
    let (_popover, area, cx) = open_area(cx);
    cx.simulate_input("first");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("c");
    cx.run_until_parked();
    draw_window(cx);
    draw_window(cx);

    let caret = cx
        .read(|cx| area.read(cx).caret_bounds())
        .expect("the area painted its caret");
    let surface = cx
        .debug_bounds(COMPLETION_POPOVER_SELECTOR)
        .expect("the popover is drawn");
    let area_bounds = cx
        .read(|cx| area.read(cx).painted_bounds())
        .expect("the area painted");
    assert_eq!(
        surface.top(),
        caret.bottom(),
        "the popover's top is the caret line's bottom"
    );
    assert!(
        surface.top() < area_bounds.bottom(),
        "it opens inside the area, not under its bottom edge"
    );
}

#[gpui::test]
fn accepting_a_prefix_name_does_not_reopen_the_list(cx: &mut TestAppContext) {
    let (popover, area, cx) = open_area(cx);
    cx.simulate_input("con");
    cx.run_until_parked();
    assert!(cx.read(|cx| popover.read(cx).is_open()));

    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(cx.read(|cx| area.read(cx).text()), "continent");
    assert!(
        !cx.read(|cx| popover.read(cx).is_open()),
        "the accepted name prefixes \"continents\", yet the list stays closed"
    );

    cx.simulate_input("s");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| popover.read(cx).matches().to_vec()),
        vec![String::from("continents")],
        "typing again re-opens it"
    );
}
