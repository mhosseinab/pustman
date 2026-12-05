//! The resizable vertical split the response view is embedded in: the request
//! editor's own content on top, the [`response_viewer::ResponseView`] a send's result
//! lands in below, and a drag handle between them that moves the boundary.
//!
//! The split itself is `ui`'s shared [`ResizableSplit`], which the GraphQL editor
//! uses too; its fraction is the app-wide [`PaneSplits::request_response`], persisted
//! with the dock sizes in the workspace layout.

use ui::prelude::*;
use workspace::PaneSplits;

use crate::RequestEditor;

/// Test hook: the drag handle between the request and response panes.
pub(crate) const SPLIT_HANDLE_SELECTOR: &str = "response-split-handle";

/// Test hook: the 1 px line drawn inside the handle.
pub(crate) const SPLIT_LINE_SELECTOR: &str = "response-split-line";

/// How far one Up or Down press moves the handle: a nudge, not a jump.
#[cfg(test)]
pub(crate) const KEYBOARD_STEP: f32 = ui::components::resizable_split::SPLIT_KEYBOARD_STEP;

/// The request pane's floor: its breadcrumb, URL row, tab bar and section caption
/// (about 150 px) plus 120 px of editor body. It wins when the window is too short for
/// both floors — the response yields first.
const REQUEST_PANE_MIN_PX: f32 = 270.;

/// The response pane's floor while there is room: its status header plus 80 px of body.
const RESPONSE_PANE_MIN_PX: f32 = 120.;

/// The handle's accessible name.
const SPLIT_LABEL: &str = "Resize the request and response panes";

/// `request_content` above `response`, in the shared request/response split whose
/// handle focuses through `focus`. Every resize writes [`PaneSplits`], so every open
/// editor — REST or GraphQL — follows and the layout row saves it.
pub(crate) fn request_response_split<V: 'static>(
    focus: &FocusHandle,
    request_content: AnyElement,
    response: AnyElement,
    cx: &mut Context<V>,
) -> AnyElement {
    let splits = PaneSplits::get(cx);
    ResizableSplit::new(
        cx.entity_id(),
        SPLIT_HANDLE_SELECTOR,
        (ElementId::from(focus), SPLIT_HANDLE_SELECTOR),
        SplitAxis::Vertical,
        splits.request_response,
        focus,
    )
    .label(SharedString::new_static(SPLIT_LABEL))
    .line_selector(SPLIT_LINE_SELECTOR)
    .min_first(px_to_rems(REQUEST_PANE_MIN_PX))
    .min_second(px_to_rems(RESPONSE_PANE_MIN_PX))
    .first(request_content)
    .second(response)
    .on_resize(|fraction, _window, cx| {
        let splits = PaneSplits::get(cx);
        PaneSplits::set(
            PaneSplits {
                request_response: *fraction,
                ..splits
            },
            cx,
        );
    })
    .into_any_element()
}

impl RequestEditor {
    /// The editor's body in one resizable split: `request_content` above, the embedded
    /// [`response_viewer::ResponseView`] below, the handle between them.
    pub(super) fn render_response_split(
        &self,
        request_content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let response = v_flex()
            .size_full()
            .min_h_0()
            .child(self.response_view.clone())
            .into_any_element();
        request_response_split(&self.split_focus, request_content, response, cx)
    }
}

#[cfg(test)]
#[path = "response_split_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "response_split_divider_tests.rs"]
mod divider_tests;

#[cfg(test)]
#[path = "response_split_keyboard_tests.rs"]
mod keyboard_tests;
