//! `response_viewer` — what a send comes back with, on screen: the status line
//! (REQ-RESP-01), the body (REQ-RESP-02), the headers table (REQ-RESP-05), the cookies
//! table (REQ-RESP-02) and, when a
//! send failed, the error panel (REQ-RESP-08).
//!
//! [`ResponseView`] is the entity a host embeds (the request editor puts it under its own panes).
//! It owns the status line, the Body/Headers tabs and the two panes below them, and takes
//! the send result through [`ResponseView::set_response`] (a GraphQL send's through
//! [`ResponseView::set_response_with_protocol`], which adds the `errors[]` panel,
//! REQ-GQL-05) — or its failure through
//! [`ResponseView::set_error`]. The input type is [`http_engine::Response`] — there is no
//! parallel model here.

mod body_selection;
mod body_view;
pub mod cookie_dialog;
mod cookie_form;
mod cookies_tab;
mod error_panel;
pub mod event_stream_view;
mod find;
pub mod graphql_errors;
mod grpc_status;
mod headers_view;
mod hex_view;
mod json_copy;
mod json_syntax;
mod large_body;
pub mod log_toolbar;
// Named apart from `log_toolbar::` so the Verify filter counts only its own tests.
pub mod pretty;
mod preview;
mod request_as_sent;
mod save_body;
pub mod session_log;
#[cfg(test)]
#[path = "log_toolbar_review_tests.rs"]
mod toolbar_review_tests;
// Named apart from `session_log::` so the Verify filter counts only its own tests.
#[cfg(test)]
mod session_log_full_payload_tests;
#[cfg(test)]
mod session_log_keys_tests;
pub mod session_store;
pub mod set_secret;
pub mod sse_raw_view;
mod status_line;
mod table_cells;
mod text_selection;
mod timeline;

pub use body_view::{BodyEvent, BodyView};
pub use cookies_tab::{CookiesTab, ParsedCookie};
pub use event_stream_view::{EventStreamView, StreamClosed};
pub use headers_view::{HeaderRow, HeadersView};
pub use save_body::write_body;
pub use status_line::StatusLine;
pub use timeline::TimelineTab;

use std::sync::Arc;

use gpui::Task;
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Subscription, Window,
};
use grpc_client::unary::GrpcResponse;
use http_engine::{Response, ResponseBody, SendInput, TransportError};
use ui::prelude::*;

use crate::error_panel::ErrorPanel;
use crate::graphql_errors::{GraphQlErrors, GraphQlErrorsPanel};
use crate::grpc_status::{GrpcMetadata, GrpcStatusPanel, GrpcStatusSummary};
use crate::set_secret::FailedSend;
use crate::status_line::body_size;

/// The key context the response viewer answers in. The default keymaps bind
/// `response::Find` here (`assets/keymaps/`, REQ-RESP-03); its handler lands with find.
const RESPONSE_VIEW_CONTEXT: &str = "ResponseViewer";

/// The debug key the body pane renders under — the test hook that lets
/// `VisualTestContext::debug_bounds` prove the body is (not) on screen (the `toast.rs`
/// pattern). The error panel replaces it, so the two never render together. Exported
/// beside [`STATUS_LINE_SELECTOR`] so host crates' embedded-view tests name it
/// instead of spelling the literal; `selector_exports_tests.rs` pins the value.
pub const BODY_PANE_SELECTOR: &str = "response-body-pane";

/// The debug key the status line renders under — the test hook that proves a response's
/// status line is on screen. It renders only while the view holds a response, so finding
/// it also proves one arrived. `request_editor` re-exports this key for its embedded-view
/// tests.
pub const STATUS_LINE_SELECTOR: &str = "status-line";

/// The tabs across the top of the response, in order. later changes append here (Cookies,
/// Timeline); the bar is built from this list, so a new tab is one line and nothing else.
const TAB_TITLES: [&str; 4] = ["Body", "Headers", "Cookies", "Timeline"];
/// Where the body renders.
const BODY_TAB: usize = 0;
/// Where the headers table renders.
const HEADERS_TAB: usize = 1;
/// Where the cookies table renders.
const COOKIES_TAB: usize = 2;
/// Where the timeline renders.
const TIMELINE_TAB: usize = 3;

/// The response region: status line on top, tabs, and the selected pane below.
pub struct ResponseView {
    focus_handle: FocusHandle,
    /// The status line for the response on screen, precomputed when it arrived — except
    /// a streamed body's size, which lands with its read and is fed in through
    /// [`BodyEvent::Measured`].
    status_line: Option<StatusLine>,
    tab_bar: Entity<TabBar>,
    selected_tab: usize,
    body: Entity<BodyView>,
    headers: Entity<HeadersView>,
    cookies: Entity<CookiesTab>,
    timeline: Entity<TimelineTab>,
    /// An event-stream response's live log (REQ-SSE-01), shown in the Body pane's place.
    /// Replacing or dropping it stops the stream it reads.
    event_stream: Option<Entity<EventStreamView>>,
    /// The Events | Raw switch over `event_stream`.
    sse_pane: Option<Entity<sse_raw_view::SseBodyPane>>,
    /// The failed send on screen instead of its body (REQ-RESP-08).
    error: Option<TransportError>,
    /// The send the failure came with, captured when the panel is built:
    /// what its Resend answers are checked against.
    failed_send: Option<FailedSend>,
    /// The response on screen, kept for `response::SaveBody` and `response::CopyBody`
    /// (REQ-RESP-07): the actions save and copy the bytes it arrived as.
    response: Option<Arc<Response>>,
    /// The in-flight save / copy (REQ-RESP-07). Stored so a second one replaces
    /// (cancels) the first (AGENTS.md › Async).
    save_task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    /// A GraphQL response's `errors[]`, shown above its body (REQ-GQL-05); `None` for
    /// every other response and for a GraphQL one without errors.
    graphql_errors: Option<Arc<GraphQlErrors>>,
    /// The parse that fills [`Self::graphql_errors`]. Replacing it with the next
    /// response's cancels it, so only the newest response's errors land.
    graphql_errors_task: Option<Task<()>>,
    /// A gRPC response's status and metadata (REQ-GRPC-05); `None` for every other
    /// response. While set it relabels the status pill and replaces the Headers pane.
    grpc: Option<GrpcView>,
    /// The body pane's events and the subscription carrying them — re-pointed at the
    /// rebuilt pane in [`Self::clear`].
    _body_subscription: Subscription,
    /// The shown event stream's close, which fills in the status line's Time and Size.
    _event_stream_subscription: Option<Subscription>,
    _tab_bar_subscription: Subscription,
}

impl ResponseView {
    /// An empty viewer: the "no response yet" empty state until [`Self::set_response`].
    pub fn new(cx: &mut Context<Self>) -> Self {
        let tab_bar = cx.new(|cx| TabBar::new(cx).section().with_tabs(tabs()));
        let _tab_bar_subscription = cx.subscribe(&tab_bar, Self::on_tab_bar_event);
        let body = cx.new(BodyView::new);
        let _body_subscription = cx.subscribe(&body, Self::on_body_event);
        Self {
            focus_handle: cx.focus_handle(),
            status_line: None,
            tab_bar,
            selected_tab: BODY_TAB,
            body,
            headers: cx.new(HeadersView::new),
            cookies: cx.new(CookiesTab::new),
            timeline: cx.new(TimelineTab::new),
            event_stream: None,
            sse_pane: None,
            error: None,
            failed_send: None,
            response: None,
            save_task: None,
            copy_task: None,
            graphql_errors: None,
            graphql_errors_task: None,
            grpc: None,
            _body_subscription,
            _event_stream_subscription: None,
            _tab_bar_subscription,
        }
    }

    /// Show this response. It is dismantled once here — the body goes to [`BodyView`]
    /// without a copy, the headers to [`HeadersView`], and the status line precomputes
    /// its texts — so `render` only lays out what arrived.
    pub fn set_response(&mut self, response: Response, cx: &mut Context<Self>) {
        let response = Arc::new(response);
        self.graphql_errors = None;
        self.graphql_errors_task = None;
        self.grpc = None;
        self.error = None;
        self.failed_send = None;
        self.response = Some(Arc::clone(&response));
        self.status_line = Some(StatusLine::new(
            ElementId::from(&self.focus_handle),
            response.status,
            response.reason.clone(),
            response.timings.total,
            body_size(&response.body),
        ));
        self.headers
            .update(cx, |headers, cx| headers.set_headers(&response.headers, cx));
        self.cookies
            .update(cx, |cookies, cx| cookies.set_headers(&response.headers, cx));
        self.timeline
            .update(cx, |timeline, cx| timeline.set_response(&response, cx));
        self.body
            .update(cx, |body, cx| body.set_body(Arc::clone(&response), cx));
        self.event_stream = match &response.body {
            ResponseBody::EventStream(stream) => {
                let stream = stream.clone();
                Some(cx.new(|cx| EventStreamView::new(stream, cx)))
            }
            ResponseBody::Bytes(_) | ResponseBody::File { .. } | ResponseBody::Spilled { .. } => {
                None
            }
        };
        self._event_stream_subscription = self
            .event_stream
            .as_ref()
            .map(|events| cx.subscribe(events, Self::on_stream_closed));
        self.sse_pane = match (&response.body, &self.event_stream) {
            (ResponseBody::EventStream(stream), Some(events)) => {
                let (stream, events) = (stream.clone(), events.clone());
                Some(cx.new(|cx| sse_raw_view::SseBodyPane::new(events, stream, cx)))
            }
            _ => None,
        };
        let counts = TabCounts {
            headers: Some(response.headers.len()),
            cookies: Some(self.cookies.read(cx).rows().len()),
        };
        self.tab_bar
            .update(cx, |tab_bar, cx| tab_bar.set_tabs(tabs_with(counts), cx));
        cx.notify();
    }

    /// [`Self::set_response`] for a send listed under `protocol` (`SendEvent::protocol`:
    /// `None` for HTTP). A [`http_engine::graphql::PROTOCOL`] response also has its
    /// `errors[]` lifted into the GraphQL errors panel above the body (REQ-GQL-05). The
    /// body is parsed once, on a background task — a streamed or spilled body is read
    /// from disk there — and never in `render`.
    pub fn set_response_with_protocol(
        &mut self,
        response: Response,
        protocol: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.set_response(response, cx);
        if protocol != Some(http_engine::graphql::PROTOCOL) {
            return;
        }
        let Some(response) = self.response.clone() else {
            return;
        };
        // `Decision:` an event-stream GraphQL response (subscriptions) holds no body to
        // parse; its events show in the session log instead.
        if matches!(response.body, ResponseBody::EventStream(_)) {
            return;
        }
        self.graphql_errors_task = Some(cx.spawn(async move |this, cx| {
            let parsed = cx
                .background_spawn(async move {
                    body_view::body_bytes(&response)
                        .map(|bytes| graphql_errors::parse_errors(&bytes))
                })
                .await;
            // A body that cannot be read already shows its read error in the body
            // pane (`BodyView::set_body`); there is then no errors array to show.
            let errors = parsed.ok().flatten().map(Arc::new);
            if let Err(_released) = this.update(cx, |view, cx| {
                view.graphql_errors = errors;
                cx.notify();
            }) {
                // Handled: the view went away with its window; nobody is left to show
                // the errors to.
            }
        }));
    }

    /// Show a gRPC call's outcome (REQ-GRPC-05): its reply message in the Body tab, its
    /// status as the header's pill with the message and decoded details above the
    /// reply, and its headers and trailers under "Metadata & trailers".
    pub fn set_grpc_response(&mut self, response: GrpcResponse, cx: &mut Context<Self>) {
        self.set_response(grpc_status::as_http_response(&response), cx);
        let summary = GrpcStatusSummary::new(&response);
        self.status_line = self
            .status_line
            .take()
            .map(|line| line.with_pill_label(summary.pill_label.clone()));
        let metadata = GrpcMetadata::new(&response, cx);
        let counts = TabCounts {
            headers: Some(response.headers.len() + response.trailers.len()),
            cookies: Some(self.cookies.read(cx).rows().len()),
        };
        self.tab_bar.update(cx, |tab_bar, cx| {
            tab_bar.set_tabs(tabs_titled(counts, grpc_status::METADATA_TAB_TITLE), cx)
        });
        self.grpc = Some(GrpcView { summary, metadata });
        cx.notify();
    }

    /// The response on screen, if any.
    pub fn response(&self) -> Option<&Arc<Response>> {
        self.response.as_ref()
    }

    /// The live log of the event-stream response on screen, if it is one.
    pub fn event_stream(&self) -> Option<&Entity<EventStreamView>> {
        self.event_stream.as_ref()
    }

    /// The event-stream Body pane with its Events | Raw switch.
    pub fn sse_pane(&self) -> Option<&Entity<sse_raw_view::SseBodyPane>> {
        self.sse_pane.as_ref()
    }

    /// Show this failed send instead of a response (REQ-RESP-08). The panel takes the
    /// region over whole, so the previous response's status line is cleared with it
    ///: no old "200 OK" sits above the new failure. With no status line the
    /// tabs and panes are off screen too — the same region state [`Self::clear`] leaves
    /// for a send that produced no response.
    pub fn set_error(&mut self, error: TransportError, cx: &mut Context<Self>) {
        self.status_line = None;
        self.grpc = None;
        self.graphql_errors = None;
        self.graphql_errors_task = None;
        self.event_stream = None;
        self._event_stream_subscription = None;
        self.sse_pane = None;
        // The failure replaces the response: Save body and Copy body must not act on
        // the bytes of the response it replaced.
        self.response = None;
        self.error = Some(error);
        self.failed_send = crate::set_secret::capture_failed_send(cx);
        cx.notify();
    }

    /// The secrets the error panel says have no value — an `UnresolvedSecret` failure's
    /// names — when that is what it shows: the editors leave that failure to the panel
    /// (its "Set <name>" buttons) instead of repeating it.
    pub fn unresolved_secret_names(&self) -> Option<&[String]> {
        match self.error.as_ref()? {
            TransportError::UnresolvedSecret { names } => Some(names),
            _ => None,
        }
    }

    /// [`Self::set_error`] for a send's own failure: the panel is bound to `send` — the
    /// inputs this very send ran with, or [`None`] when it never got that far — and
    /// never to whatever another send left installed app-wide.
    pub fn set_send_error(
        &mut self,
        error: TransportError,
        send: Option<Arc<SendInput>>,
        cx: &mut Context<Self>,
    ) {
        self.set_error(error, cx);
        self.failed_send = send.map(FailedSend::new);
    }

    /// Start the region over for the next outcome: what the previous response
    /// showed — its status line, its panes, its held bytes — is gone and the "no
    /// response yet" empty state is back, while the view itself stays alive with its
    /// in-flight [`Self::save_body`] / [`Self::copy_body`] tasks untouched. Replacing
    /// the entity with a fresh [`ResponseView`] would drop those tasks, and a dropped
    /// [`gpui::Task`] is cancelled (AGENTS.md › Async).
    ///
    /// `Decision:` the four panes are rebuilt rather than asked to clear themselves:
    /// they have no shared "nothing shown" state, and a rebuilt pane is exactly what a
    /// fresh [`ResponseView`] gave the callers this replaces — minus the dropped tasks.
    ///
    /// `Decision:` the selected tab survives a clear. Every send clears the region, and
    /// someone re-sending to watch the Headers or Timeline tab keeps watching it instead
    /// of being thrown back to Body each time.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.status_line = None;
        self.response = None;
        self.event_stream = None;
        self._event_stream_subscription = None;
        self.sse_pane = None;
        self.error = None;
        self.failed_send = None;
        self.graphql_errors = None;
        self.graphql_errors_task = None;
        self.grpc = None;
        self.body = cx.new(BodyView::new);
        self._body_subscription = cx.subscribe(&self.body, Self::on_body_event);
        self.headers = cx.new(HeadersView::new);
        self.cookies = cx.new(CookiesTab::new);
        self.timeline = cx.new(TimelineTab::new);
        self.tab_bar
            .update(cx, |tab_bar, cx| tab_bar.set_tabs(tabs(), cx));
        cx.notify();
    }

    /// What the region under the tabs shows: the error panel after a failed send
    /// (REQ-RESP-08), otherwise the selected tab's pane.
    fn pane(&self, cx: &App) -> AnyElement {
        match &self.error {
            Some(error) => ErrorPanel::new(ElementId::from(&self.focus_handle), error)
                .with_failed_send(self.failed_send.clone())
                .into_any_element(),
            None => match self.selected_tab {
                HEADERS_TAB => match &self.grpc {
                    Some(grpc) => grpc.metadata.render(cx),
                    None => self.headers.clone().into_any_element(),
                },
                COOKIES_TAB => self.cookies.clone().into_any_element(),
                TIMELINE_TAB => self.timeline.clone().into_any_element(),
                // A GraphQL response's errors sit above its (partial) data, the body.
                _ => v_flex()
                    .size_full()
                    .min_h_0()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .when_some(
                        self.grpc
                            .as_ref()
                            .filter(|grpc| grpc.summary.has_panel())
                            .map(|grpc| grpc.summary.clone()),
                        |pane, summary| {
                            pane.child(GrpcStatusPanel::new(
                                &ElementId::from(&self.focus_handle),
                                summary,
                            ))
                        },
                    )
                    .when_some(self.graphql_errors.clone(), |pane, errors| {
                        pane.child(GraphQlErrorsPanel::new(
                            ElementId::from(&self.focus_handle),
                            errors,
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .debug_selector(|| BODY_PANE_SELECTOR.to_owned())
                            .map(|pane| match &self.sse_pane {
                                Some(sse_pane) => pane.child(sse_pane.clone()),
                                None => pane.child(self.body.clone()),
                            }),
                    )
                    .into_any_element(),
            },
        }
    }

    /// The tab bar's events: moving the selection with the arrows or activating a tab
    /// with the mouse shows that tab's pane.
    fn on_tab_bar_event(
        &mut self,
        tab_bar: Entity<TabBar>,
        event: &TabBarEvent,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        // The bar's current selection is the truth; an event that no longer describes it
        // is a stale echo and is dropped (`workspace::pane_tabs`).
        if index != tab_bar.read(cx).selected() {
            return;
        }
        self.selected_tab = index;
        cx.notify();
    }

    /// The body pane's events: a streamed body's measured length is fed into the
    /// precomputed status line, whose Size metric knew no size when the response arrived.
    /// With no status line — a failure replaced the response — there is nothing to
    /// update.
    fn on_body_event(
        &mut self,
        _body: Entity<BodyView>,
        event: &BodyEvent,
        cx: &mut Context<Self>,
    ) {
        let BodyEvent::Measured { len } = event;
        let Some(status_line) = &mut self.status_line else {
            return;
        };
        status_line.set_body_size(*len);
        cx.notify();
    }
}

impl ResponseView {
    /// The shown stream closed: its duration and byte count fill the status line's
    /// Time and Size, which stayed unmeasured while it ran.
    fn on_stream_closed(
        &mut self,
        _events: Entity<EventStreamView>,
        closed: &StreamClosed,
        cx: &mut Context<Self>,
    ) {
        let Some(status_line) = &mut self.status_line else {
            return;
        };
        status_line.set_total(closed.elapsed);
        status_line.set_body_size(closed.received);
        cx.notify();
    }
}

impl Render for ResponseView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .size_full()
            .min_h_0()
            .px(DynamicSpacing::Base12.rems(cx))
            .pt(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .key_context(RESPONSE_VIEW_CONTEXT)
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::save_body))
            .on_action(cx.listener(Self::copy_body))
            .track_focus(&self.focus_handle)
            .map(|this| match &self.status_line {
                Some(status_line) => this
                    .child(
                        div()
                            .debug_selector(|| STATUS_LINE_SELECTOR.to_owned())
                            .child(status_line.clone()),
                    )
                    .child(
                        div()
                            .border_b_1()
                            .border_color(cx.theme().colors().border_variant)
                            .child(self.tab_bar.clone()),
                    )
                    .child(v_flex().flex_1().min_h_0().child(self.pane(cx))),
                // A failed send that never produced a response still gets its panel:
                // with no response the body region is the whole area (REQ-RESP-08).
                None => this.child(match &self.error {
                    Some(error) => ErrorPanel::new(ElementId::from(&self.focus_handle), error)
                        .with_failed_send(self.failed_send.clone())
                        .into_any_element(),
                    None => empty_state(cx).into_any_element(),
                }),
            })
    }
}

impl Focusable for ResponseView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The response viewer's init-order hook (`pustman::init` runs it after its
/// dependencies). The views are created by their hosts; the app-level actions live
/// with their feature — [`cookie_dialog`] answers `cookies::Manage` (REQ-HTTP-08).
pub fn init(cx: &mut App) {
    body_view::init(cx);
    text_selection::init(cx);
    cookie_dialog::init(cx);
}

/// The tabs, built from [`TAB_TITLES`] so later changes append there and nowhere else.
fn tabs() -> Vec<Tab> {
    tabs_with(TabCounts::default())
}

/// What the Headers and Cookies tabs count for the response on screen (the
/// mockup's `Headers 11` / `Cookies 3`); `None` before a response arrived.
#[derive(Clone, Copy, Default)]
struct TabCounts {
    headers: Option<usize>,
    cookies: Option<usize>,
}

/// The tabs with their counts. The count is part of the tab's accessible name too
/// (`Tab::accessible_label`), so it is never only a visual detail.
fn tabs_with(counts: TabCounts) -> Vec<Tab> {
    tabs_titled(counts, TAB_TITLES[HEADERS_TAB])
}

/// [`tabs_with`] with the Headers tab under `headers_title` — a gRPC response's
/// "Metadata & trailers".
fn tabs_titled(counts: TabCounts, headers_title: &'static str) -> Vec<Tab> {
    TAB_TITLES
        .iter()
        .enumerate()
        .map(|(index, title)| {
            let count = match index {
                HEADERS_TAB => counts.headers,
                COOKIES_TAB => counts.cookies,
                _ => None,
            };
            let title = if index == HEADERS_TAB {
                headers_title
            } else {
                *title
            };
            Tab::new(("response-tab", index), title).count(count)
        })
        .collect()
}

/// What a gRPC response adds to the region (REQ-GRPC-05).
struct GrpcView {
    summary: GrpcStatusSummary,
    metadata: GrpcMetadata,
}

/// A child element id under `base`: a stable, frame-unique identity for an element that
/// carries a tooltip or otherwise stays stateful.
pub(crate) fn child_id(base: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::from((base.clone(), name))
}

/// The empty-state heading's colour: the theme's body text — `text/primary` in
/// the design reference's theme roles (`docs/design/design_system.md`). A [`Headline`] with no
/// colour of its own inherits its container's text colour, and this pane's container
/// sets none, so the heading fell back to GPUI's default — near-black on the dark
/// theme's background. `empty_state_tests` holds the token to the design reference's 4.5:1 text
/// contrast in both bundled themes.
const EMPTY_STATE_HEADING_COLOR: Color = Color::Default;

/// The state before the first response: what this region will show, and how to get one.
fn empty_state(cx: &App) -> impl IntoElement {
    v_flex()
        .size_full()
        .justify_center()
        .items_center()
        .gap(DynamicSpacing::Base04.rems(cx))
        .child(
            Headline::new("No response yet")
                .size(HeadlineSize::Small)
                .color(EMPTY_STATE_HEADING_COLOR),
        )
        .child(
            Label::new("Send a request to see its status, headers and body here.")
                .color(Color::Muted),
        )
        .child(send_hint(cx))
}

/// The debug selector on the empty state's "how to send" line.
pub(crate) const SEND_HINT_SELECTOR: &str = "response-empty-send-hint";

/// The empty state's second line: how to send, with the binding read from the
/// keymap so it follows a rebind — "Press Ctrl+Enter or click Send.", or just "Click
/// Send." when nothing binds `request::Send`.
fn send_hint(cx: &App) -> impl IntoElement {
    let text = send_hint_text(cx);
    // The text rides on a second selector so tests can read what the line says.
    let text_selector = format!("{SEND_HINT_SELECTOR}-{text}");
    div()
        .debug_selector(|| SEND_HINT_SELECTOR.to_owned())
        .child(
            div()
                .debug_selector(move || text_selector)
                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted)),
        )
}

pub(crate) fn send_hint_text(cx: &App) -> String {
    match ui::keymap_binding_text(&pustman_actions::request::Send, cx) {
        Some(keys) => format!("Press {keys} or click Send."),
        None => "Click Send.".to_owned(),
    }
}

// Named apart from `graphql_errors::` so the Verify filter counts only its own tests.
#[cfg(test)]
#[path = "graphql_errors_race_tests.rs"]
mod graphql_race_tests;

#[cfg(test)]
#[path = "clear_tests.rs"]
mod clear_tests;

// Named apart from `event_stream_view::` so the Verify filter counts only its own tests.
#[cfg(test)]
#[path = "event_stream_lifetime_tests.rs"]
mod event_stream_lifetime_tests;

#[cfg(test)]
#[path = "empty_state_tests.rs"]
mod empty_state_tests;

#[cfg(test)]
#[path = "set_error_status_line_tests.rs"]
mod set_error_tests;

#[cfg(test)]
#[path = "body_size_feedback_tests.rs"]
mod body_size_feedback_tests;

#[cfg(test)]
#[path = "large_body_megabyte_tests.rs"]
mod large_body_megabyte_tests;

#[cfg(test)]
#[path = "selector_exports_tests.rs"]
mod selector_exports_tests;

#[cfg(test)]
#[path = "table_cells_tests.rs"]
mod table_cells_tests;

#[cfg(test)]
#[path = "set_secret_resend_tests.rs"]
mod set_secret_resend_tests;

#[cfg(test)]
#[path = "set_secret_panel_tests.rs"]
mod set_secret_panel_tests;

#[cfg(test)]
#[path = "set_secret_send_tests.rs"]
mod set_secret_send_tests;

#[cfg(test)]
#[path = "set_error_body_tests.rs"]
mod set_error_body_tests;
