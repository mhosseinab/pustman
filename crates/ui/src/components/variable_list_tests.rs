//! Rows of a [`VariableList`] keep their own heights: a 28 px day header between
//! 40 px entries (board 21:4498).

use gpui::{
    Context, ElementId, IntoElement, ListAlignment, ListState, ParentElement, Render, Styled,
    TestAppContext, Window, div, px,
};

use super::VariableList;
use crate::test_support::{draw_window, init_test};

struct Rows {
    state: ListState,
}

impl Render for Rows {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size(px(300.)).child(VariableList::new(
            self.state.clone(),
            |index| ElementId::from(if index == 0 { "day-today" } else { "entry-1" }),
            |index, _, _| {
                div()
                    .h(px(if index == 0 { 28. } else { 40. }))
                    .into_any_element()
            },
        ))
    }
}

#[gpui::test]
fn test_variable_list_rows_keep_their_own_heights(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Rows {
        state: ListState::new(2, ListAlignment::Top, px(100.)),
    });
    draw_window(cx);
    let header = cx.debug_bounds("day-today").expect("the header draws");
    let entry = cx.debug_bounds("entry-1").expect("the entry draws");
    assert_eq!(header.size.height, px(28.));
    assert_eq!(entry.size.height, px(40.));
    assert_eq!(entry.top(), header.bottom());
}
