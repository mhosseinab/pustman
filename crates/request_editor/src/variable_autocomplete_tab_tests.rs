//! Tab while the completion list is open accepts the highlighted name even though the
//! default keymap binds Tab to `window::FocusNext` at the window root: the popover's
//! deeper key context wins.

use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, TestAppContext, VisualTestContext, Window, div,
};
use pustman_actions::window::FocusNext;
use text_input::TextArea;
use ui::test_support::{draw_window, init_test};

use super::{
    CompletionInsert, CompletionSource, CompletionTarget, CompletionTrigger, VariableAutocomplete,
};

struct NameSource;

impl CompletionSource for NameSource {
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger> {
        let query = text.get(..caret)?;
        (!query.is_empty()).then(|| CompletionTrigger {
            query: query.to_string(),
            replace_range: 0..caret,
        })
    }

    fn items(&self, query: &str) -> Vec<String> {
        ["baseUrl", "token"]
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
        SharedString::new_static("Variables")
    }
}

/// Stands in for the workspace root: the `Workspace` key context and a `FocusNext`
/// handler that only counts.
struct Root {
    popover: Entity<VariableAutocomplete>,
    focus_next_count: usize,
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Workspace")
            .on_action(cx.listener(|this, _: &FocusNext, _window, _cx| {
                this.focus_next_count += 1;
            }))
            .child(self.popover.clone())
    }
}

fn open_root(cx: &mut TestAppContext) -> (Entity<Root>, Entity<TextArea>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    cx.update(|cx| {
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    let mut area = None;
    let (root, cx) = cx.add_window_view(|window, cx| {
        let field = cx.new(|cx| TextArea::new(window, cx));
        area = Some(field.clone());
        let popover = cx.new(|cx| {
            VariableAutocomplete::with_source(
                CompletionTarget::Area(field),
                Box::new(NameSource),
                window,
                cx,
            )
        });
        Root {
            popover,
            focus_next_count: 0,
        }
    });
    let area = area.expect("the window built the area");
    cx.update(|window, cx| {
        window.activate_window();
        let focus = area.focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    (root, area, cx)
}

#[gpui::test]
fn test_tab_in_the_open_completion_list_accepts_instead_of_moving_focus(cx: &mut TestAppContext) {
    let (root, area, cx) = open_root(cx);
    cx.simulate_input("ba");
    cx.run_until_parked();
    draw_window(cx);
    let popover = cx.read(|cx| root.read(cx).popover.clone());
    assert!(cx.read(|cx| popover.read(cx).is_open()));

    cx.simulate_keystrokes("tab");
    cx.run_until_parked();

    assert_eq!(cx.read(|cx| area.read(cx).text()), "baseUrl");
    assert_eq!(
        cx.read(|cx| root.read(cx).focus_next_count),
        0,
        "the completion's Tab wins over the root's FocusNext"
    );
}

#[gpui::test]
fn test_tab_with_the_list_closed_reaches_the_root_focus_next(cx: &mut TestAppContext) {
    let (root, _area, cx) = open_root(cx);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| root.read(cx).focus_next_count), 1);
}
