//! The picker's placeholder names its query field for assistive technology, so a screen
//! reader announces "Filter requests" rather than an unnamed text box.

use gpui::{
    AnyElement, App, Context, ElementId, IntoElement, SharedString, TestAppContext, Window,
};
use ui::Label;
use ui::test_support::{draw_window, init_test};

use super::{Picker, PickerDelegate};

struct NamedDelegate;

impl PickerDelegate for NamedDelegate {
    fn match_count(&self) -> usize {
        0
    }

    fn selected_index(&self) -> usize {
        0
    }

    fn set_selected_index(&mut self, _index: usize, _cx: &mut Context<Picker<Self>>) {}

    fn update_matches(&mut self, _query: &str, _cx: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    fn dismissed(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        _index: usize,
        _selected: bool,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        Label::new("unused").into_any_element()
    }

    fn match_key(&self, index: usize) -> ElementId {
        ElementId::from(format!("match-{index}"))
    }

    fn placeholder_text(&self) -> SharedString {
        SharedString::new_static("Filter requests")
    }
}

#[gpui::test]
fn the_query_field_is_named_by_the_pickers_placeholder(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        crate::init(cx);
    });
    let (picker, cx) = cx.add_window_view(|window, cx| Picker::new(NamedDelegate, window, cx));
    draw_window(cx);

    let label = cx.read(|cx| picker.read(cx).query.read(cx).accessible_label().cloned());
    assert_eq!(label.as_deref(), Some("Filter requests"));
}
