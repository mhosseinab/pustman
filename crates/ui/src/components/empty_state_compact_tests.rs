//! A compact empty state's title is one 20 px line (14 px text) and its copy 16 px
//! lines (12 px text), board 21:5479.

use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};

use super::EmptyState;
use crate::icons::IconName;
use crate::test_support::{draw_window, init_test};

struct Compact;

impl Render for Compact {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size(px(231.)).child(
            EmptyState::new("history-empty", IconName::History, "No requests sent yet")
                .description("Recorded here.")
                .compact(),
        )
    }
}

#[gpui::test]
fn test_compact_empty_state_uses_panel_text_sizes(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_view, cx) = cx.add_window_view(|_, _| Compact);
    draw_window(cx);
    let title = cx.debug_bounds("history-empty-title").expect("title draws");
    let description = cx
        .debug_bounds("history-empty-description")
        .expect("copy draws");
    assert_eq!(title.size.height, px(20.));
    assert_eq!(description.size.height, px(16.));
}
