//! The status bar: the strip along the bottom edge of the workspace (PRD §3). Other
//! crates drop their readouts into it — environment, cookies, console — through
//! [`StatusBar::add_left_item`] and [`StatusBar::add_right_item`].

use gpui::{AnyView, Context, ElementId, EntityId, IntoElement, ParentElement, Render, Window};
use ui::prelude::*;

/// The status bar's stable element id: fixed, one singleton region of the shell.
pub(crate) const STATUS_BAR_ID: &str = "status-bar";

/// Debug selectors for the two item groups: tests can tell the anchored-left side from
/// the anchored-right side.
pub(crate) const LEFT_ITEMS_SELECTOR: &str = "status-bar-left";
pub(crate) const RIGHT_ITEMS_SELECTOR: &str = "status-bar-right";

/// The status bar's height: the design reference's `layout.statusBar`, 28 px. The toast
/// layer anchors its stack to it (`toast_layer.rs`), so the height lives here — the one
/// place that knows it.
pub(crate) const STATUS_BAR_HEIGHT_PX: f32 = 28.;

/// The strip along the bottom edge: items anchored left, items anchored right.
pub struct StatusBar {
    left_items: Vec<AnyView>,
    right_items: Vec<AnyView>,
    /// Items that have nothing to show right now ([`Self::set_item_hidden`]). They keep
    /// their place but are left out of the row, so they take no slot and no gap.
    hidden: Vec<EntityId>,
}

impl StatusBar {
    /// An empty status bar, waiting for items.
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            left_items: Vec::new(),
            right_items: Vec::new(),
            hidden: Vec::new(),
        }
    }

    /// Add an item to the left side.
    pub fn add_left_item(&mut self, view: impl Into<AnyView>, cx: &mut Context<Self>) {
        self.left_items.push(view.into());
        cx.notify();
    }

    /// Add an item to the right side.
    pub fn add_right_item(&mut self, view: impl Into<AnyView>, cx: &mut Context<Self>) {
        self.right_items.push(view.into());
        cx.notify();
    }

    /// Hide or show the item `entity_id`. A hidden item keeps its place among the
    /// others, so showing it again puts it back where it was added.
    pub fn set_item_hidden(&mut self, entity_id: EntityId, hidden: bool, cx: &mut Context<Self>) {
        let is_hidden = self.hidden.contains(&entity_id);
        if hidden == is_hidden {
            return;
        }
        if hidden {
            self.hidden.push(entity_id);
        } else {
            self.hidden.retain(|id| *id != entity_id);
        }
        cx.notify();
    }

    /// Whether the item `entity_id` is hidden ([`Self::set_item_hidden`]).
    pub fn is_item_hidden(&self, entity_id: EntityId) -> bool {
        self.hidden.contains(&entity_id)
    }

    /// The items on one side that are shown right now.
    fn shown<'a>(&'a self, items: &'a [AnyView]) -> impl Iterator<Item = AnyView> + 'a {
        items
            .iter()
            .filter(|item| !self.hidden.contains(&item.entity_id()))
            .cloned()
    }

    /// The items anchored to the left, in the order they were added.
    pub fn left_items(&self) -> &[AnyView] {
        &self.left_items
    }

    /// The items anchored to the right, in the order they were added.
    pub fn right_items(&self) -> &[AnyView] {
        &self.right_items
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        h_flex()
            .id(STATUS_BAR_ID)
            .debug_selector(|| STATUS_BAR_ID.to_owned())
            .w_full()
            .h(px_to_rems(STATUS_BAR_HEIGHT_PX))
            .flex_none()
            .bg(colors.status_bar_background)
            .border_t_1()
            .border_color(colors.border_variant)
            .overflow_hidden()
            .px(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(
                h_flex()
                    .debug_selector(|| LEFT_ITEMS_SELECTOR.to_owned())
                    .min_w_0()
                    .overflow_hidden()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .children(self.shown(&self.left_items).map(status_item)),
            )
            // Push the right-side items to the far edge.
            .child(h_flex().flex_1())
            .child(
                h_flex()
                    .debug_selector(|| RIGHT_ITEMS_SELECTOR.to_owned())
                    .min_w_0()
                    .overflow_hidden()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .children(self.shown(&self.right_items).map(status_item)),
            )
    }
}

/// One status item in its stable place. The element id and the debug selector both come
/// from the item's entity, so hover, focus and test hitboxes survive items being added or
/// reordered — and `VisualTestContext::debug_bounds` can find the rendered item.
fn status_item(item: AnyView) -> impl IntoElement {
    let entity_id = item.entity_id();
    h_flex()
        .id(ElementId::from(("status-item", entity_id)))
        .debug_selector(move || status_item_selector(entity_id))
        .child(item)
}

/// The debug selector [`status_item`] puts on one item's rendered element — the one
/// string tests hand to `VisualTestContext::debug_bounds`.
pub(crate) fn status_item_selector(entity_id: EntityId) -> String {
    format!("status-item-{entity_id}")
}

#[cfg(test)]
#[path = "status_bar_hidden_tests.rs"]
mod hidden_tests;
