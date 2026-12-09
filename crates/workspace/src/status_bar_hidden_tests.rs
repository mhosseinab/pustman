//! A status item with nothing to show is left out of the row, so it takes no slot or gap
//! beside its neighbours, and comes back in its own place when shown again.

use gpui::{Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window};
use ui::prelude::*;
use ui::test_support::{draw_window, init_test};

use crate::status_bar::{StatusBar, status_item_selector};

struct Readout(&'static str);

impl Render for Readout {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(self.0)
    }
}

fn bar_with_two_right_items(
    cx: &mut TestAppContext,
) -> (
    Entity<StatusBar>,
    Entity<Readout>,
    Entity<Readout>,
    &mut VisualTestContext,
) {
    cx.update(init_test);
    let (bar, cx) = cx.add_window_view(|_window, cx| StatusBar::new(cx));
    let (first, second) = bar.update(cx, |bar, cx| {
        let first = cx.new(|_| Readout("Environment"));
        let second = cx.new(|_| Readout("Update"));
        bar.add_right_item(first.clone(), cx);
        bar.add_right_item(second.clone(), cx);
        (first, second)
    });
    draw_window(cx);
    (bar, first, second, cx)
}

fn drawn(cx: &mut VisualTestContext, item: &Entity<Readout>) -> bool {
    cx.debug_bounds(status_item_selector(item.entity_id()).leak())
        .is_some()
}

#[gpui::test]
fn a_hidden_status_item_takes_no_slot_in_the_bar(cx: &mut TestAppContext) {
    let (bar, first, second, cx) = bar_with_two_right_items(cx);
    assert!(drawn(cx, &second), "a shown item has its slot");

    bar.update(cx, |bar, cx| {
        bar.set_item_hidden(second.entity_id(), true, cx)
    });
    draw_window(cx);

    assert!(!drawn(cx, &second), "the hidden item has no slot");
    assert!(drawn(cx, &first), "its neighbour still draws");
    assert!(cx.read(|cx| bar.read(cx).is_item_hidden(second.entity_id())));
}

#[gpui::test]
fn a_status_item_shown_again_returns_to_its_place(cx: &mut TestAppContext) {
    let (bar, first, second, cx) = bar_with_two_right_items(cx);

    bar.update(cx, |bar, cx| {
        bar.set_item_hidden(first.entity_id(), true, cx);
        bar.set_item_hidden(first.entity_id(), false, cx);
    });
    draw_window(cx);

    let first_bounds = cx
        .debug_bounds(status_item_selector(first.entity_id()).leak())
        .expect("the item is back");
    let second_bounds = cx
        .debug_bounds(status_item_selector(second.entity_id()).leak())
        .expect("its neighbour draws");
    assert!(
        first_bounds.left() < second_bounds.left(),
        "the item came back before the one added after it"
    );
}
