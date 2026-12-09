//! An empty tab bar has nothing to select, so selecting on it must not tell the owner
//! that tab 0 was selected.

use gpui::TestAppContext;

use crate::components::tab::Tab;
use crate::components::tab_bar::{TabBar, TabBarEvent};
use crate::test_support::init_test;

#[gpui::test]
fn selecting_on_an_empty_tab_bar_emits_no_selected_event(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (bar, cx) = cx.add_window_view(|_, cx| TabBar::new(cx));
    let mut events = cx.events(&bar);

    bar.update(cx, |bar, cx| bar.set_selected(3, cx));
    cx.run_until_parked();

    let emitted: Vec<TabBarEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(emitted.is_empty(), "an empty bar emitted {emitted:?}");
    assert_eq!(cx.read(|cx| bar.read(cx).selected()), 0);
}

#[gpui::test]
fn selecting_on_a_tab_bar_with_tabs_still_emits_the_clamped_index(cx: &mut TestAppContext) {
    cx.update(init_test);
    let (bar, cx) = cx.add_window_view(|_, cx| {
        TabBar::new(cx).with_tabs(vec![
            Tab::new("first", "First"),
            Tab::new("second", "Second"),
        ])
    });
    let mut events = cx.events(&bar);

    bar.update(cx, |bar, cx| bar.set_selected(9, cx));
    cx.run_until_parked();

    let emitted: Vec<TabBarEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(emitted, vec![TabBarEvent::Selected { index: 1 }]);
}
