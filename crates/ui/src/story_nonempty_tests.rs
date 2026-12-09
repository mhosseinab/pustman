//! Laying out is not drawing: a section whose component renders nothing still gets
//! bounds, just with no area. Every story section must take up space, so a component
//! that silently renders nothing fails here.

use gpui::{TestAppContext, px};

use crate::story::{ComponentStory, STORY_SECTIONS};
use crate::test_support::{draw_window, init_test};

#[gpui::test]
fn every_story_section_draws_a_component_with_area(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (_story, cx) = cx.add_window_view(|_, cx| ComponentStory::new(cx));
    draw_window(cx);

    for section in STORY_SECTIONS {
        let bounds = cx
            .debug_bounds(section)
            .unwrap_or_else(|| panic!("{section} did not lay out"));
        assert!(
            bounds.size.width > px(0.) && bounds.size.height > px(0.),
            "{section} rendered nothing: {bounds:?}"
        );
    }
}
