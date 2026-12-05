//! GraphQL subscriptions in the editor (REQ-GQL-04): when the chosen operation is a
//! `subscription`, the URL row's Send becomes Subscribe / Unsubscribe and the response
//! pane becomes the Message log (`response_viewer`'s [`SessionLog`], as WebSocket and
//! gRPC streams show theirs).
//!
//! - Subscribe resolves the request as a send does — `graphql::to_http_request`, then
//!   `prepare` (variables, secrets, auth) off the foreground — and opens it over
//!   `graphql-transport-ws` (`websocket_client::graphql_ws`) on the endpoint's `ws(s)`
//!   URL. The session [`Task`] lives in the editor, so closing the tab drops it.
//! - Every event is redacted with the send's secrets before it reaches the log, and
//!   recorded into one Console entry and History row ([`SessionRecording`]).
//! - Unsubscribe sends `complete` and closes the socket; the log ends with the close.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{
    Auth, CloseReason, GraphQlRequest, KeyValue, SecretValues, SessionError, SessionEvent,
    WebSocketRequest, redact_text,
};
use futures::StreamExt as _;
use gpui::{AnyElement, AsyncApp, Context, Entity, Role, SharedString, Task, WeakEntity, Window};
use gpui_tokio::Tokio;
use graphql_parser::query::{Definition, OperationDefinition};
use http_engine::graphql::{self, PROTOCOL};
use http_engine::{AppliedAuth, RequestBody, prepare};
use response_viewer::session_log::SessionLog;
use response_viewer::session_store::{PreparedEvent, SessionStore};
use serde_json::Value;
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack};
use websocket_client::connect::ConnectNetwork;
use websocket_client::graphql_ws::{GraphqlSubscription, GraphqlWsHandle, subscribe_graphql};

use super::{GraphQlEditor, http_shape};
use crate::SecretSources;
use crate::send::InlineError;
use crate::session_recording::SessionRecording;
use crate::websocket_editor::pipeline_inline_error;

/// The debug selector of the subscription's status line above the Message log.
pub const GRAPHQL_SUBSCRIPTION_STATUS_SELECTOR: &str = "graphql-subscription-status";

/// How long the server has to answer `connection_init`.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the tab's subscription is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscriptionPhase {
    /// No subscription was made in this tab.
    Idle,
    /// Resolving and opening the socket.
    Connecting,
    /// The server acknowledged; events arrive.
    Open,
    /// The subscription ended (completed, failed or unsubscribed).
    Ended,
}

/// The subscription session of a GraphQL tab: its log and the socket in flight.
pub(super) struct SubscriptionSession {
    store: Entity<SessionStore>,
    log: Entity<SessionLog>,
    phase: SubscriptionPhase,
    /// Whether the chosen operation is a `subscription`, recomputed on query and
    /// operation changes rather than in `render`.
    pub(super) is_subscription: bool,
    handle: Option<GraphqlWsHandle>,
    /// The session; dropping it closes the socket.
    task: Option<Task<()>>,
    recording: Option<SessionRecording>,
    secrets: SecretValues,
}

impl SubscriptionSession {
    pub(super) fn new(
        request: &GraphQlRequest,
        window: &mut Window,
        cx: &mut Context<GraphQlEditor>,
    ) -> Self {
        let store = cx.new(|_| SessionStore::new(SecretValues::new()));
        let log = cx.new(|cx| SessionLog::new_in(store.clone(), window, cx));
        Self {
            store,
            log,
            phase: SubscriptionPhase::Idle,
            is_subscription: is_subscription_operation(
                &request.query,
                request.operation_name.as_deref(),
            ),
            handle: None,
            task: None,
            recording: None,
            secrets: SecretValues::new(),
        }
    }

    fn is_live(&self) -> bool {
        matches!(
            self.phase,
            SubscriptionPhase::Connecting | SubscriptionPhase::Open
        )
    }
}

/// Whether the operation `operation_name` picks in `document` (the only one when
/// `None`) is a `subscription`. A document that does not parse is not one: it sends as
/// a query, and the send reports why.
pub fn is_subscription_operation(document: &str, operation_name: Option<&str>) -> bool {
    let Ok(parsed) = graphql_parser::parse_query::<&str>(document) else {
        return false;
    };
    let mut operations = parsed
        .definitions
        .iter()
        .filter_map(|definition| match definition {
            Definition::Operation(operation) => Some(operation),
            Definition::Fragment(_) => None,
        });
    let chosen = match operation_name {
        Some(name) => operations.find(|operation| {
            let named = match operation {
                OperationDefinition::Query(query) => query.name,
                OperationDefinition::Mutation(mutation) => mutation.name,
                OperationDefinition::Subscription(subscription) => subscription.name,
                OperationDefinition::SelectionSet(_) => None,
            };
            named == Some(name)
        }),
        None => operations.next(),
    };
    matches!(chosen, Some(OperationDefinition::Subscription(_)))
}

/// What a subscription needs from the editor, taken when Subscribe is pressed.
struct SubscribeInput {
    draft: GraphQlRequest,
    ancestors: Vec<Auth>,
    scopes: std::sync::Arc<ScopeStack>,
    sources: SecretSources,
}

/// The request ready for `subscribe_graphql`: everything resolved.
struct Resolved {
    request: WebSocketRequest,
    subscription: GraphqlSubscription,
    settings: http_engine::SendSettings,
    secrets: SecretValues,
}

/// Resolve the subscription off the foreground: `prepare` reads the keychain.
fn resolve_subscription(input: &SubscribeInput) -> Result<Resolved, InlineError> {
    let http = graphql::to_http_request(&input.draft).map_err(|error| InlineError {
        message: error.to_string(),
        fix: String::from("Fix the variables JSON."),
    })?;
    let ancestors: Vec<&Auth> = input.ancestors.iter().collect();
    let prepared = prepare(
        &http,
        &ancestors,
        &input.scopes,
        input.sources.store.as_ref(),
        input.sources.key_of.as_ref(),
        &mut DynamicValues::new(),
    )
    .map_err(|error| pipeline_inline_error(&error))?;
    match prepared.auth {
        AppliedAuth::None | AppliedAuth::Applied => {}
        AppliedAuth::Unsupported { .. } => {
            return Err(InlineError {
                message: String::from("Subscriptions support Basic, Bearer and API key auth."),
                fix: String::from("Choose one of those, or No Auth."),
            });
        }
        AppliedAuth::Incomplete { kind, missing } => {
            return Err(InlineError {
                message: format!("{kind} auth needs a {missing}."),
                fix: String::from("Fill it in or choose No Auth."),
            });
        }
    }
    let resolved = prepared.resolved;
    let body: Value = match &resolved.body {
        RequestBody::Bytes(bytes) => serde_json::from_slice(bytes).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let mut url = resolved.url.clone();
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    if url.set_scheme(scheme).is_err() {
        return Err(InlineError {
            message: format!("{} cannot be opened as a WebSocket.", url.scheme()),
            fix: String::from("Use an http(s) or ws(s) URL."),
        });
    }
    let headers = resolved
        .headers
        .into_iter()
        // The send's JSON body header means nothing on an upgrade request.
        .filter(|header| !header.name.eq_ignore_ascii_case("content-type"))
        .map(|header| KeyValue {
            key: header.name,
            value: Some(header.value),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        })
        .collect();
    Ok(Resolved {
        request: WebSocketRequest {
            id: input.draft.id,
            name: input.draft.name.clone(),
            url: url.to_string(),
            headers,
            params: Vec::new(),
            subprotocols: Vec::new(),
            // Already applied by `prepare`.
            auth: Auth::None,
            settings: None,
            saved_messages: Vec::new(),
            extra: BTreeMap::new(),
        },
        subscription: GraphqlSubscription {
            query: body
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            variables: body.get("variables").cloned(),
            operation_name: body
                .get("operationName")
                .and_then(Value::as_str)
                .map(str::to_owned),
            init_payload: None,
        },
        settings: resolved.settings,
        secrets: prepared.secrets_used,
    })
}

impl GraphQlEditor {
    pub fn subscription_phase(&self) -> SubscriptionPhase {
        self.subscription.phase
    }

    /// The Message log of the last subscription.
    pub fn subscription_log(&self) -> &Entity<SessionLog> {
        &self.subscription.log
    }

    pub fn subscription_store(&self) -> &Entity<SessionStore> {
        &self.subscription.store
    }

    /// Whether the URL row shows Subscribe / Unsubscribe and the pane the Message log.
    pub fn shows_subscription(&self) -> bool {
        self.subscription.is_subscription || self.subscription.is_live()
    }

    pub fn is_subscribed(&self) -> bool {
        self.subscription.is_live()
    }

    pub(super) fn refresh_operation_kind(&mut self) {
        self.subscription.is_subscription =
            is_subscription_operation(&self.draft.query, self.draft.operation_name.as_deref());
    }

    /// Subscribe or Unsubscribe, whichever the button shows.
    pub(super) fn toggle_subscription(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_live() {
            self.unsubscribe(cx);
        } else {
            self.subscribe(cx);
        }
    }

    /// Open the chosen subscription; the log restarts with it.
    pub fn subscribe(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_live() {
            return;
        }
        let cleared = self.subscription.store.update(cx, |store, cx| {
            let cleared = store.clear();
            cx.notify();
            cleared
        });
        // Dropping the old events deletes their spill files: file IO.
        cx.background_spawn(async move { drop(cleared) }).detach();
        self.inline_error = None;
        self.subscription.phase = SubscriptionPhase::Connecting;
        self.subscription.handle = None;
        self.subscription.recording = None;
        self.subscription.secrets = SecretValues::new();
        let input = SubscribeInput {
            draft: self.draft.clone(),
            ancestors: self.auth_ancestors(cx),
            scopes: self.scopes.clone(),
            sources: self.secret_sources.clone(),
        };
        let installation_key = self.installation_key.clone();
        let secret_store = self.secret_sources.store.clone();
        let shape = http_shape(&self.draft);
        self.subscription.task = Some(cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_spawn(async move { resolve_subscription(&input) })
                .await;
            let resolved = match resolved {
                Ok(resolved) => resolved,
                Err(error) => {
                    update(&this, cx, move |editor, cx| {
                        editor.subscription.phase = SubscriptionPhase::Ended;
                        editor.subscription.task = None;
                        editor.inline_error = Some(error);
                        cx.notify();
                    });
                    return;
                }
            };
            let secrets = resolved.secrets;
            let runtime = cx.update(|cx| Tokio::handle(cx));
            let network = ConnectNetwork {
                settings: resolved.settings,
                secret_store: Some(secret_store),
                runtime,
            };
            let mut recording =
                SessionRecording::new(PROTOCOL, &resolved.request.url, shape, secrets.clone())
                    .recorded_in(installation_key);
            let opened = subscribe_graphql(
                &resolved.request,
                &[],
                resolved.subscription,
                ACK_TIMEOUT,
                network,
            );
            let (handle, mut events) = match opened {
                Ok(session) => session,
                Err(error) => {
                    let failed = SessionEvent::Error(SessionError {
                        message: error.user_message(),
                    });
                    recording.record(&failed);
                    let inline = InlineError {
                        message: error.user_message(),
                        fix: error.suggested_fix().to_string(),
                    };
                    update(&this, cx, move |editor, cx| {
                        recording.finish(cx);
                        editor.subscription.phase = SubscriptionPhase::Ended;
                        editor.subscription.task = None;
                        editor.inline_error = Some(inline);
                        cx.notify();
                    });
                    return;
                }
            };
            update(&this, cx, |editor, cx| {
                editor.subscription.handle = Some(handle);
                editor.subscription.recording = Some(recording);
                editor.subscription.secrets = secrets.clone();
                cx.notify();
            });
            let mut closed = false;
            while let Some(event) = events.next().await {
                closed = matches!(event, SessionEvent::Closed { .. });
                let connected = matches!(event, SessionEvent::Connected { .. });
                let error = match &event {
                    SessionEvent::Error(error) => Some(redact_text(&error.message, &secrets)),
                    _ => None,
                };
                update(&this, cx, |editor, cx| {
                    editor.record_subscription_event(&event, cx);
                    if connected {
                        editor.subscription.phase = SubscriptionPhase::Open;
                        cx.notify();
                    }
                });
                let prepared = Tokio::spawn(cx, {
                    let secrets = secrets.clone();
                    async move { SessionStore::prepare(event, &secrets).await }
                });
                let Ok(prepared) = prepared.await else {
                    return;
                };
                update(&this, cx, move |editor, cx| {
                    editor.on_subscription_event(prepared, error, cx);
                    if closed {
                        editor.subscription_ended(cx);
                    }
                });
                if closed {
                    break;
                }
            }
            if !closed {
                update(&this, cx, |editor, cx| editor.subscription_ended(cx));
            }
        }));
        cx.notify();
    }

    /// Send `complete` and close the socket; the log ends with the close.
    pub fn unsubscribe(&mut self, cx: &mut Context<Self>) {
        match &self.subscription.handle {
            Some(handle) => handle.stop(),
            None => {
                // Still resolving or connecting: drop the attempt.
                if self.subscription.task.take().is_some() {
                    self.subscription.phase = SubscriptionPhase::Ended;
                }
            }
        }
        cx.notify();
    }

    fn record_subscription_event(&mut self, event: &SessionEvent, cx: &mut Context<Self>) {
        if let Some(recording) = self.subscription.recording.as_mut() {
            recording.record(event);
            recording.publish(cx);
        }
    }

    fn on_subscription_event(
        &mut self,
        prepared: std::io::Result<PreparedEvent>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match prepared {
            Ok(prepared) => self.subscription.store.update(cx, |store, cx| {
                store.push_prepared(prepared);
                cx.notify();
            }),
            Err(error) => {
                self.inline_error = Some(InlineError {
                    message: format!("A message could not be kept in the log: {error}"),
                    fix: String::new(),
                });
            }
        }
        if let Some(message) = error {
            self.inline_error = Some(InlineError {
                message,
                fix: String::from("Check the URL, the query and that the server is running."),
            });
        }
        cx.notify();
    }

    fn subscription_ended(&mut self, cx: &mut Context<Self>) {
        if let Some(recording) = self.subscription.recording.take() {
            recording.finish(cx);
        }
        self.subscription.phase = SubscriptionPhase::Ended;
        self.subscription.handle = None;
        self.subscription.task = None;
        cx.notify();
    }

    /// The tab closed with a live subscription: end its Console entry and History row.
    pub(super) fn end_subscription_on_release(&mut self, cx: &mut gpui::App) {
        if let Some(mut recording) = self.subscription.recording.take() {
            recording.record(&SessionEvent::Closed {
                reason: CloseReason::Client,
            });
            recording.finish(cx);
        }
    }

    /// The response pane of a subscription: the status line over the Message log.
    pub(super) fn render_subscription_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let (text, color, icon) = match self.subscription.phase {
            SubscriptionPhase::Idle => (
                "Subscribe to start receiving events.",
                Color::Muted,
                IconName::Play,
            ),
            SubscriptionPhase::Connecting => ("Connecting…", Color::Muted, IconName::LoaderCircle),
            SubscriptionPhase::Open => ("Subscribed", Color::Success, IconName::Circle),
            SubscriptionPhase::Ended => ("Subscription ended", Color::Muted, IconName::Check),
        };
        let text = SharedString::new_static(text);
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .id(ElementId::Name(SharedString::new_static(
                        GRAPHQL_SUBSCRIPTION_STATUS_SELECTOR,
                    )))
                    .debug_selector(|| GRAPHQL_SUBSCRIPTION_STATUS_SELECTOR.to_string())
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .flex_none()
                    .min_w_0()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .px(DynamicSpacing::Base12.rems(cx))
                    .py(DynamicSpacing::Base06.rems(cx))
                    .border_b_1()
                    .border_color(cx.theme().colors().border_variant)
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(text).size(LabelSize::Small).color(color)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.subscription.log.clone()),
            )
            .into_any_element()
    }
}

/// Run `change` on the editor if the tab is still open.
fn update(
    this: &WeakEntity<GraphQlEditor>,
    cx: &mut AsyncApp,
    change: impl FnOnce(&mut GraphQlEditor, &mut Context<GraphQlEditor>),
) {
    // An error means the tab closed; the session task goes with it.
    this.update(cx, change).ok();
}

#[cfg(test)]
#[path = "graphql_subscription_tests.rs"]
mod tests;
