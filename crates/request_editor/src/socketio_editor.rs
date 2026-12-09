//! The Socket.IO request tab (PRD REQ-SIO-01..04): a [`SocketIoEditor`] item holding a
//! [`SocketIoRequest`] draft.
//!
//! - The request side has the URL (the [`UrlBar`]'s field), the Engine.IO path, the
//!   namespace, the handshake `auth` payload and timeout, and the [`Headers`] table; the
//!   Message tab composes an emit (event name, ordered arguments as Text, JSON or Binary,
//!   and an ack switch); the Listen tab edits the listen list and the all-events toggle.
//! - The response side is the shared Message log ([`SessionLog`] over a [`SessionStore`])
//!   under a status line. Event rows carry the event name, and an ack reply carries the
//!   same ack id as the emit it answers.
//! - The listen list filters live: each received event is checked against the editor's
//!   current [`ListenFilter`], so an edit applies to the next event without reconnecting.
//! - The session runs on a stored [`Task`]; Disconnect leaves the namespace, and closing
//!   the tab drops the task and its [`SocketIoStream`], which closes the transport.
//! - Errors (an unresolved variable, an auth payload that is not a JSON object, a refused
//!   namespace, an argument that does not compose) show inline under the URL row, and each
//!   session leaves one Console entry.
//! - `workspace::Save` writes a `.socketio.json` item through the shared save path.
//!
//! `Decision:` the connection state, the composer kinds and the error wording are the
//! WebSocket editor's ([`ConnectionState`], [`ComposerKind`], `pipeline_inline_error`);
//! the URL and headers resolve through `http_engine::prepare` on a body-less `GET`, the
//! WebSocket editor's order, and path, namespace and auth payload resolve their
//! `{{variables}}` with `variables::resolve`. The auth payload is never logged: the
//! namespace connect packet is not a log row.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use api_model::{
    Auth, Body, CloseReason, HttpRequest, ItemId, KeyValue, Method, Request, SecretValues,
    SessionError, SessionEvent, SocketIoRequest,
};
use console::ConsoleStore;
use console::record_session_error;
use console::session_entry::SessionRecorder;
use futures::StreamExt as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, AsyncApp, Context, ElementId, Entity,
    FocusHandle, Focusable, IntoElement, ParentElement, Render, Role, SharedString, Subscription,
    Task, WeakEntity, Window,
};
use gpui_tokio::Tokio;
use http_engine::{PipelineError, SendSettings, prepare};
use pustman_actions::request::FocusUrlBar;
use pustman_actions::workspace::{NewSocketIoRequest, Save};
use response_viewer::session_log::SessionLog;
use response_viewer::session_store::{PreparedEvent, SessionStore};
use text_input::{TextArea, TextInput, TextInputEvent};
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack};
use websocket_client::connect::ConnectNetwork;
use websocket_client::frames::CloseInitiator;
use websocket_client::socketio::{SocketIoHandle, connect_socketio_version};
use websocket_client::socketio_emit::{ListenFilter, SocketIoEmitter};
use websocket_client::socketio_version::SocketIoVersion;
use workspace::Workspace;

use crate::headers::{Headers, HeadersEvent};
use crate::open_item::{OpenItemError, RequestKind, register_opener};
use crate::save::{SavesToFile, file_in, save_tab, start_save, window_root};
use crate::send::InlineError;
use crate::session_binding::{self, SessionBinding};
use crate::session_recording::SessionRecording;
use crate::socketio_version_picker;
use crate::url_bar::{UrlBar, UrlBarEvent};
use crate::variable_line::{LineInputs, VariableLine, VariableLineEntry, VariableLineHost};
use crate::websocket_editor::{
    ComposerKind, ConnectionState, pipeline_inline_error, resolve_inline_error,
    unset_variable_error,
};
use crate::workspace_connect::{KeptUnbound, WorkspaceConnect, render_notice};
use crate::{HistoryOrigin, OpenedFromHistory, REQUEST_EDITOR_CONTEXT, SecretSources};

/// The protocol label the Console shares for Socket.IO sessions.
pub const PROTOCOL: &str = "socketio";

/// The debug selector of the inline error under the URL row.
pub const SOCKETIO_INLINE_ERROR_SELECTOR: &str = "socketio-inline-error";

/// The debug selector of the status line; its text rides on a second selector,
/// `{SOCKETIO_STATUS_SELECTOR}-{text}`.
pub const SOCKETIO_STATUS_SELECTOR: &str = "socketio-status";

/// The name a new Socket.IO tab is born with.
const NEW_REQUEST_NAME: &str = "Untitled Socket.IO Request";

/// The request tab strip, in order.
const MESSAGE_TAB_INDEX: usize = 0;
const LISTEN_TAB_INDEX: usize = 1;
const HEADERS_TAB_INDEX: usize = 2;
const HANDSHAKE_TAB_INDEX: usize = 3;

/// One argument of the emit composer.
pub struct EmitArgument {
    /// Stable for the row's element ids while rows come and go.
    id: u64,
    kind: ComposerKind,
    input: Entity<TextInput>,
}

impl EmitArgument {
    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    pub fn kind(&self) -> ComposerKind {
        self.kind
    }
}

/// One open Socket.IO request.
pub struct SocketIoEditor {
    focus_handle: FocusHandle,
    draft: SocketIoRequest,
    /// The request as of the last save: the dirty dot compares against it.
    saved: SocketIoRequest,
    url_bar: Entity<UrlBar>,
    headers: Entity<Headers>,
    path_input: Entity<TextInput>,
    namespace_input: Entity<TextInput>,
    timeout_input: Entity<TextInput>,
    auth_payload_input: Entity<TextArea>,
    /// The v2 / v3 / v4 segmented picker on the Handshake tab (`socketio_version_picker`).
    version_bar: Entity<TabBar>,
    event_input: Entity<TextInput>,
    arguments: Vec<EmitArgument>,
    next_argument_id: u64,
    ack: bool,
    listen_input: Entity<TextInput>,
    filter: ListenFilter,
    tab_bar: Entity<TabBar>,
    active_tab: usize,
    state: ConnectionState,
    inline_error: Option<InlineError>,
    store: Entity<SessionStore>,
    log: Entity<SessionLog>,
    /// The running session; dropping it closes the transport.
    session: Option<Task<()>>,
    handle: Option<SocketIoHandle>,
    emitter: Option<SocketIoEmitter>,
    scopes: Arc<ScopeStack>,
    /// Each `{{variable}}` the tab uses and what it resolves to (`variable_line`).
    variable_line: VariableLine,
    secret_sources: SecretSources,
    /// The workspace this tab belongs to, as the scope wire says (`session_binding`).
    binding: SessionBinding,
    save_root: Option<PathBuf>,
    had_file_in: Option<PathBuf>,
    file_gone: bool,
    split_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// The HTTP request the URL and Headers pieces are built from, and that
/// `http_engine::prepare` resolves: a body-less `GET` of the same URL.
pub(crate) fn http_shape(request: &SocketIoRequest) -> HttpRequest {
    HttpRequest {
        id: request.id,
        name: request.name.clone(),
        method: Method::Get,
        url: request.url.clone(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: request.headers.clone(),
        body: Body::None,
        auth: Auth::None,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// The listen field's text: the event names, comma-separated.
fn listen_text(listen: &[String]) -> String {
    listen.join(", ")
}

fn parse_listen(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn single_line_input(
    placeholder: &'static str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<SocketIoEditor>,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        TextInput::new(window, cx)
            .with_placeholder(SharedString::new_static(placeholder))
            .in_field_box()
    });
    input.update(cx, |input, cx| input.set_text(text, cx));
    input.read(cx).focus_handle(cx).tab_stop(true);
    input
}

impl SocketIoEditor {
    /// An editor for `request`; it starts clean and idle.
    pub fn new(request: SocketIoRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let had_file_in =
            file_in(&request.id, window_root(window, cx).as_deref(), cx).map(|file| file.root);
        let shape = http_shape(&request);
        let url_bar = cx.new(|cx| UrlBar::new(Method::Get, request.url.clone(), window, cx));
        let headers = cx.new(|cx| Headers::new(&shape, window, cx));
        let path_input = single_line_input("/socket.io", &request.path, window, cx);
        let namespace_input = single_line_input("/", &request.namespace, window, cx);
        let timeout_text = request
            .handshake_timeout_ms
            .map(|timeout| timeout.to_string())
            .unwrap_or_default();
        let timeout_input = single_line_input("Default (send timeout)", &timeout_text, window, cx);
        let auth_payload_input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_content_font()
                .with_placeholder("{\"token\": \"{{token}}\"}")
        });
        auth_payload_input.update(cx, |area, cx| area.set_text(&request.auth_payload, cx));
        auth_payload_input.read(cx).focus_handle(cx).tab_stop(true);
        let version = socketio_version_picker::version_of(&request);
        auth_payload_input.update(cx, |area, cx| {
            area.set_read_only(!version.carries_auth(), cx)
        });
        let version_bar = socketio_version_picker::new_version_bar(version, cx);
        let event_input = single_line_input("Event name", "", window, cx);
        let listen_input = single_line_input(
            "e.g. news, weather",
            &listen_text(&request.listen),
            window,
            cx,
        );
        let tab_bar = cx.new(|cx| {
            TabBar::new(cx).section().with_tabs(
                [
                    ("socketio-tab-message", "Message"),
                    ("socketio-tab-listen", "Listen"),
                    ("socketio-tab-headers", "Headers"),
                    ("socketio-tab-handshake", "Handshake"),
                ]
                .into_iter()
                .map(|(id, label)| {
                    Tab::new(
                        SharedString::new_static(id),
                        SharedString::new_static(label),
                    )
                })
                .collect(),
            )
        });
        let (store, log) = Self::new_log(SecretValues::new(), window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&url_bar, window, Self::on_url_bar_event),
            cx.subscribe_in(&headers, window, Self::on_headers_event),
            cx.subscribe_in(&path_input, window, Self::on_field_event),
            cx.subscribe_in(&namespace_input, window, Self::on_field_event),
            cx.subscribe_in(&timeout_input, window, Self::on_field_event),
            cx.subscribe_in(&listen_input, window, Self::on_field_event),
            cx.subscribe_in(&auth_payload_input, window, Self::on_auth_payload_event),
            cx.subscribe_in(&tab_bar, window, Self::on_tab_bar_event),
            cx.subscribe_in(&version_bar, window, Self::on_version_bar_event),
            cx.observe_global::<workspace::PaneSplits>(|_editor, cx| cx.notify()),
        ];
        let filter = ListenFilter::from_request(&request);
        let mut editor = Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            saved: request.clone(),
            draft: request,
            url_bar,
            headers,
            path_input,
            namespace_input,
            timeout_input,
            auth_payload_input,
            version_bar,
            event_input,
            arguments: Vec::new(),
            next_argument_id: 0,
            ack: false,
            listen_input,
            filter,
            tab_bar,
            active_tab: MESSAGE_TAB_INDEX,
            state: ConnectionState::Idle,
            inline_error: None,
            store,
            log,
            session: None,
            handle: None,
            emitter: None,
            scopes: Arc::new(ScopeStack::new()),
            variable_line: VariableLine::default(),
            secret_sources: SecretSources::default(),
            binding: SessionBinding::default(),
            save_root: None,
            had_file_in,
            file_gone: false,
            split_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        };
        editor.add_argument(ComposerKind::Json, window, cx);
        editor
    }

    fn new_log(
        secrets: SecretValues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<SessionStore>, Entity<SessionLog>) {
        let store = cx.new(|_| SessionStore::new(secrets));
        let log = cx.new(|cx| SessionLog::new_in(store.clone(), window, cx));
        (store, log)
    }

    pub fn draft(&self) -> &SocketIoRequest {
        &self.draft
    }

    pub fn state(&self) -> &ConnectionState {
        &self.state
    }

    pub fn inline_error(&self) -> Option<&InlineError> {
        self.inline_error.as_ref()
    }

    pub fn log(&self) -> &Entity<SessionLog> {
        &self.log
    }

    pub fn store(&self) -> &Entity<SessionStore> {
        &self.store
    }

    pub fn url_bar(&self) -> &Entity<UrlBar> {
        &self.url_bar
    }

    pub fn path_input(&self) -> &Entity<TextInput> {
        &self.path_input
    }

    pub fn namespace_input(&self) -> &Entity<TextInput> {
        &self.namespace_input
    }

    pub fn timeout_input(&self) -> &Entity<TextInput> {
        &self.timeout_input
    }

    pub fn auth_payload_input(&self) -> &Entity<TextArea> {
        &self.auth_payload_input
    }

    pub fn event_input(&self) -> &Entity<TextInput> {
        &self.event_input
    }

    pub fn listen_input(&self) -> &Entity<TextInput> {
        &self.listen_input
    }

    pub fn arguments(&self) -> &[EmitArgument] {
        &self.arguments
    }

    pub fn filter(&self) -> &ListenFilter {
        &self.filter
    }

    pub fn set_scopes(&mut self, scopes: ScopeStack, cx: &mut Context<Self>) {
        self.scopes = Arc::new(scopes);
        let scopes = self.scopes.clone();
        self.url_bar
            .update(cx, |bar, cx| bar.set_scopes(scopes.clone(), cx));
        self.headers
            .update(cx, |headers, cx| headers.set_scopes(scopes.clone(), cx));

        self.refresh_line(cx);
    }

    /// The active environment's display name (the app's scope wire sets it beside the
    /// scopes): the variable line names sources by it.
    pub fn set_environment_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.variable_line.set_environment_name(name) {
            self.refresh_line(cx);
        }
    }

    /// The variable line as it shows now — what a test reads.
    pub fn variable_line(&self) -> &[VariableLineEntry] {
        self.variable_line.entries()
    }

    /// Where the session's secret values come from (the HTTP editor's `SecretSources`).
    pub fn set_secret_sources(&mut self, sources: SecretSources, cx: &mut Context<Self>) {
        let hover = self.url_bar.read(cx).hover().clone();
        hover.update(cx, |hover, cx| {
            hover.set_secret_sources(sources.clone(), cx)
        });
        self.secret_sources = sources;
        self.refresh_line(cx);
    }

    /// A tab opened from a History row of a session recorded in the folder `origin`
    /// names, bound by the HTTP tab's History rule; idle, never connected.
    pub fn from_history(
        request: SocketIoRequest,
        origin: HistoryOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binding: SessionBinding::from_history(OpenedFromHistory::new(Some(origin))),
            ..Self::new(request, window, cx)
        }
    }

    /// A tab opened from a session History row that recorded no folder: asked about
    /// before it binds, as `RequestEditor::from_unkeyed_history`.
    pub fn from_unkeyed_history(
        request: SocketIoRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binding: SessionBinding::from_history(OpenedFromHistory::new(None)),
            ..Self::new(request, window, cx)
        }
    }

    /// The tab's workspace binding (`session_binding`).
    pub fn binding(&self) -> &SessionBinding {
        &self.binding
    }

    /// Where a tab opened from History was recorded; `None` for any other tab.
    pub fn history_origin(&self) -> Option<&HistoryOrigin> {
        self.binding.history_origin()
    }

    /// Whether History opened this tab in this session.
    pub fn is_from_history(&self) -> bool {
        self.binding.is_from_history()
    }

    /// The workspace key this tab comes back bound to after a restart.
    pub fn restore_binding(&self) -> Option<&str> {
        self.binding.restore_binding()
    }

    /// Remember `workspace_key` as the workspace this tab comes back bound to.
    pub fn set_restore_binding(&mut self, workspace_key: String) {
        self.binding.set_restore_binding(workspace_key);
    }

    /// Why the wire keeps this tab unbound, when it does.
    pub fn kept_unbound(&self) -> Option<KeptUnbound> {
        self.binding.kept_unbound()
    }

    /// What the open workspace means for this tab.
    pub fn workspace_connect(&self) -> &WorkspaceConnect {
        self.binding.workspace_connect()
    }

    /// The scope wire's word on this tab (`workspace_connect`).
    pub fn set_workspace_connect(&mut self, connect: WorkspaceConnect, cx: &mut Context<Self>) {
        if self.binding.set_workspace_connect(connect) {
            self.refresh_line(cx);
            cx.notify();
        }
    }

    /// Bind this tab to the workspace whose installation key is `installation_key`
    /// (`None`: unbound): its sessions' History rows record it.
    pub fn bind_installation_key(&mut self, installation_key: Option<String>) {
        self.binding.set_installation_key(installation_key);
    }

    /// The notice's Connect: asks through the connect confirm; binding never connects
    /// the socket.
    pub fn connect_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.binding
            .workspace_connect()
            .connect_then(window, cx, |_window, _cx| {});
    }

    pub fn focus_url_bar(&self, window: &mut Window, cx: &mut App) {
        self.url_bar.update(cx, |bar, cx| bar.focus_url(window, cx));
    }

    /// Ask the server to acknowledge the next emits.
    pub fn set_ack(&mut self, ack: bool, cx: &mut Context<Self>) {
        self.ack = ack;
        cx.notify();
    }

    /// Log every received event, or only those in the listen list; applies to the open
    /// session's next event.
    pub fn set_all_events(&mut self, all_events: bool, cx: &mut Context<Self>) {
        if self.draft.all_events != all_events {
            self.draft.all_events = all_events;
            self.edited(cx);
        }
    }

    /// Append an empty argument of `kind` to the emit composer.
    pub fn add_argument(
        &mut self,
        kind: ComposerKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = single_line_input("Argument", "", window, cx);
        self.arguments.push(EmitArgument {
            id: self.next_argument_id,
            kind,
            input,
        });
        self.next_argument_id += 1;
        cx.notify();
    }

    fn remove_argument(&mut self, id: u64, cx: &mut Context<Self>) {
        self.arguments.retain(|argument| argument.id != id);
        cx.notify();
    }

    /// Set the kind the argument at `index` is sent as.
    pub fn set_argument_kind(&mut self, index: usize, kind: ComposerKind, cx: &mut Context<Self>) {
        if let Some(argument) = self.arguments.get_mut(index) {
            argument.kind = kind;
            cx.notify();
        }
    }

    fn cycle_argument_kind(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(argument) = self.arguments.iter_mut().find(|each| each.id == id) {
            let position = ComposerKind::ALL
                .iter()
                .position(|kind| *kind == argument.kind)
                .unwrap_or(0);
            if let Some(next) = ComposerKind::ALL.get((position + 1) % ComposerKind::ALL.len()) {
                argument.kind = *next;
            }
            cx.notify();
        }
    }

    fn on_url_bar_event(
        &mut self,
        _url_bar: &Entity<UrlBar>,
        event: &UrlBarEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != UrlBarEvent::UrlChanged {
            return;
        }
        self.draft.url = self.url_bar.read(cx).url(cx);
        self.edited(cx);
    }

    fn on_headers_event(
        &mut self,
        _headers: &Entity<Headers>,
        event: &HeadersEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HeadersEvent::RowsChanged => self.draft.headers = self.headers.read(cx).rows(cx),
        }
        self.edited(cx);
    }

    /// Path, namespace, timeout and listen fields: copy them all into the draft.
    fn on_field_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        self.draft.path = self.path_input.read(cx).text();
        self.draft.namespace = self.namespace_input.read(cx).text();
        // An invalid timeout keeps the last valid one; Connect names the problem.
        if let Ok(timeout) = parse_timeout(&self.timeout_input.read(cx).text()) {
            self.draft.handshake_timeout_ms = timeout;
        }
        self.draft.listen = parse_listen(&self.listen_input.read(cx).text());
        self.edited(cx);
    }

    fn on_auth_payload_event(
        &mut self,
        _input: &Entity<TextArea>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        self.draft.auth_payload = self.auth_payload_input.read(cx).text();
        self.edited(cx);
    }

    fn on_tab_bar_event(
        &mut self,
        _tab_bar: &Entity<TabBar>,
        event: &TabBarEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        if self.active_tab != index {
            self.active_tab = index;
            cx.notify();
        }
    }

    fn on_version_bar_event(
        &mut self,
        _bar: &Entity<TabBar>,
        event: &TabBarEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        if let Some(version) = socketio_version_picker::version_at(index) {
            self.set_version(version, cx);
        }
    }

    /// The protocol revision the next connect speaks.
    pub fn version(&self) -> SocketIoVersion {
        socketio_version_picker::version_of(&self.draft)
    }

    /// Pick the protocol revision: saved in the draft, the picker follows, and the auth
    /// payload is disabled when the revision cannot send it.
    pub fn set_version(&mut self, version: SocketIoVersion, cx: &mut Context<Self>) {
        if self.version() == version {
            return;
        }
        socketio_version_picker::set_version(&mut self.draft, version);
        let index = socketio_version_picker::index_of(version);
        self.version_bar.update(cx, |bar, cx| {
            if bar.selected() != index {
                bar.set_selected(index, cx);
            }
        });
        self.auth_payload_input.update(cx, |area, cx| {
            area.set_read_only(!version.carries_auth(), cx)
        });
        self.edited(cx);
    }

    /// Why the auth payload is disabled under the chosen revision, if it is.
    pub fn auth_disabled_reason(&self) -> Option<SharedString> {
        socketio_version_picker::auth_disabled_reason(self.version())
    }

    pub fn version_bar(&self) -> &Entity<TabBar> {
        &self.version_bar
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if !self.state.is_live_session() {
            self.inline_error = None;
        }
        self.filter = ListenFilter::from_request(&self.draft);
        let shape = http_shape(&self.draft);
        self.headers
            .update(cx, |headers, cx| headers.draft_changed(&shape, cx));
        self.refresh_line(cx);
        cx.notify();
    }

    /// Open the session the draft describes, in a fresh log. Does nothing while one is
    /// open or opening.
    pub fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_live_session() {
            return;
        }
        self.inline_error = None;
        let shape = http_shape(&self.draft);
        if let Err(text) = parse_timeout(&self.timeout_input.read(cx).text()) {
            self.fail(
                InlineError {
                    message: format!("“{text}” is not a handshake timeout."),
                    fix: "Use a whole number of milliseconds, or leave it empty.".to_string(),
                },
                &shape,
                cx,
            );
            return;
        }
        self.state = ConnectionState::Connecting;
        let input = SessionInput {
            shape,
            request: self.draft.clone(),
            scopes: self.scopes.clone(),
            sources: self.secret_sources.clone(),
            installation_key: self.binding.installation_key().map(str::to_owned),
            environment: self.variable_line.environment_name().map(str::to_owned),
        };
        self.session = Some(cx.spawn_in(window, async move |this, cx| {
            run_session(this, input, cx).await;
        }));
        cx.notify();
    }

    /// Leave the namespace and close the transport.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        match &self.handle {
            Some(handle) => handle.disconnect(),
            None => {
                // Still resolving or opening: dropping the task abandons it.
                self.session = None;
                self.state = ConnectionState::Closed {
                    initiator: CloseInitiator::Client,
                    code: None,
                    reason: String::new(),
                };
            }
        }
        cx.notify();
    }

    /// Emit the composer's event with its arguments, asking for an ack when the switch
    /// is on.
    pub fn emit(&mut self, cx: &mut Context<Self>) {
        let Some(emitter) = self
            .emitter
            .as_ref()
            .filter(|_| matches!(self.state, ConnectionState::Connected { .. }))
        else {
            self.inline_error = Some(InlineError {
                message: "The event was not emitted: the session is not connected.".to_string(),
                fix: "Connect first, then emit.".to_string(),
            });
            cx.notify();
            return;
        };
        let event = self.event_input.read(cx).text().trim().to_string();
        if event.is_empty() {
            self.inline_error = Some(InlineError {
                message: "The event was not emitted: it has no name.".to_string(),
                fix: "Type the event name.".to_string(),
            });
            cx.notify();
            return;
        }
        let args: Vec<_> = self
            .arguments
            .iter()
            .map(|argument| argument.kind.composer(argument.input.read(cx).text()))
            .collect();
        match emitter.emit(&event, &args, self.ack) {
            Ok(_ack_id) => self.inline_error = None,
            Err(error) => {
                self.inline_error = Some(InlineError {
                    message: error.to_string(),
                    fix: String::new(),
                })
            }
        }
        cx.notify();
    }

    /// The session never opened: inline, and one Console entry.
    fn fail(&mut self, error: InlineError, shape: &HttpRequest, cx: &mut Context<Self>) {
        if cx.try_global::<ConsoleStore>().is_some() {
            let mut recorder = SessionRecorder::new(PROTOCOL, &shape.url, SecretValues::new());
            recorder.record(&SessionEvent::Error(SessionError {
                message: format!("{} {}", error.message, error.fix)
                    .trim()
                    .to_string(),
            }));
            recorder.push(cx);
        }
        self.fail_inline(error, cx);
    }

    fn fail_inline(&mut self, error: InlineError, cx: &mut Context<Self>) {
        // The log shows this attempt's failure, not the previous session's rows under a
        // failed status.
        let message = format!("{} {}", error.message, error.fix)
            .trim()
            .to_string();
        let cleared = self.store.update(cx, |store, cx| {
            let cleared = store.restart_with_error(SessionError { message });
            cx.notify();
            cleared
        });
        // Dropping old events can delete spill files: file IO stays off the foreground.
        cx.background_spawn(async move { drop(cleared) }).detach();
        self.inline_error = Some(error);
        self.state = ConnectionState::Failed;
        self.ended();
        cx.notify();
    }

    fn ended(&mut self) {
        self.handle = None;
        self.emitter = None;
    }

    fn on_event(&mut self, prepared: PreparedEvent, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.push_prepared(prepared);
            cx.notify();
        });
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        save_tab(self, window, cx);
    }

    fn handle_focus_url_bar(
        &mut self,
        _: &FocusUrlBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_url_bar(window, cx);
    }

    fn render_url_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let hover = self.url_bar.read(cx).hover().clone();
        let live = self.state.is_live_session();
        h_flex()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .min_w_0()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px_to_rems(32.))
                    .border_1()
                    .border_color(cx.theme().colors().border)
                    .rounded_sm()
                    .bg(cx.theme().colors().editor_background)
                    .child(
                        h_flex()
                            .flex_none()
                            .h_full()
                            .items_center()
                            .px(DynamicSpacing::Base06.rems(cx))
                            .border_r_1()
                            .border_color(cx.theme().colors().border)
                            .child(
                                div()
                                    .font_buffer(cx)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_ui_size(TextSize::Default, cx)
                                    .text_color(Color::Accent.color(cx))
                                    .child(SharedString::new_static("SIO")),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(DynamicSpacing::Base04.rems(cx))
                            .child(hover),
                    ),
            )
            .child(
                Button::new(
                    "socketio-connect",
                    SharedString::new_static(if live { "Disconnect" } else { "Connect" }),
                )
                .style(if live {
                    ButtonStyle::Outlined
                } else {
                    ButtonStyle::Filled
                })
                .size(ButtonSize::Large)
                .tooltip(Tooltip::text(if live {
                    "Leave the namespace and close the connection"
                } else {
                    "Open the Socket.IO session"
                }))
                .on_click(cx.listener(|this, _event, window, cx| {
                    if this.state.is_live_session() {
                        this.disconnect(cx);
                    } else {
                        this.connect(window, cx);
                    }
                })),
            )
            .into_any_element()
    }

    fn render_inline_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let error = self.inline_error.as_ref()?;
        Some(
            v_flex()
                .id(ElementId::Name(SharedString::new_static(
                    SOCKETIO_INLINE_ERROR_SELECTOR,
                )))
                .debug_selector(|| SOCKETIO_INLINE_ERROR_SELECTOR.to_string())
                .role(Role::Alert)
                .aria_label(SharedString::from(
                    format!("{} {}", error.message, error.fix)
                        .trim()
                        .to_string(),
                ))
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(
                    Label::new(SharedString::from(error.message.clone()))
                        .size(LabelSize::Small)
                        .color(Color::Error),
                )
                .when(!error.fix.is_empty(), |column| {
                    column.child(
                        Label::new(SharedString::from(error.fix.clone()))
                            .size(LabelSize::Small)
                            .color(Color::Hint),
                    )
                })
                .into_any_element(),
        )
    }

    /// A single-line field in its one bordered box (fix-input-box).
    fn boxed_field(
        input: &Entity<TextInput>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        field_box(&input.focus_handle(cx), window, cx)
            .child(div().flex_1().min_w_0().child(input.clone()))
    }

    fn bordered(child: impl IntoElement, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .border_1()
            .border_color(cx.theme().colors().border)
            .rounded_sm()
            .child(child)
    }

    fn field_label(text: &'static str) -> Label {
        Label::new(SharedString::new_static(text))
            .size(LabelSize::Small)
            .color(Color::Muted)
    }

    fn render_message_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let connected = matches!(self.state, ConnectionState::Connected { .. });
        let editor = cx.entity().downgrade();
        let rows: Vec<AnyElement> = self
            .arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                let id = argument.id;
                let position = index + 1;
                h_flex()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .items_center()
                    .child(
                        Button::new(
                            SharedString::from(format!("socketio-argument-kind-{id}")),
                            SharedString::new_static(argument.kind.label()),
                        )
                        .style(ButtonStyle::Subtle)
                        .tooltip(Tooltip::text("Change what this argument is sent as"))
                        .on_click(cx.listener(
                            move |this, _event, _window, cx| this.cycle_argument_kind(id, cx),
                        )),
                    )
                    .child(
                        Self::boxed_field(&argument.input, window, cx)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("socketio-argument-remove-{id}")),
                            IconName::Trash,
                            Tooltip::text(SharedString::from(format!(
                                "Remove argument {position}"
                            ))),
                        )
                        .on_click(cx.listener(
                            move |this, _event, _window, cx| this.remove_argument(id, cx),
                        )),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .size_full()
            .min_h_0()
            .gap(DynamicSpacing::Base06.rems(cx))
            .pt(DynamicSpacing::Base06.rems(cx))
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .items_center()
                    .child(
                        Self::boxed_field(&self.event_input, window, cx)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        Toggle::new("socketio-ack", "Ack", ToggleState::from(self.ack)).on_change(
                            move |state, _window, cx| {
                                if editor
                                    .update(cx, |editor, cx| {
                                        editor.set_ack(state.is_selected(), cx)
                                    })
                                    .is_err()
                                {
                                    // The tab closed under the click.
                                }
                            },
                        ),
                    )
                    .child(
                        Button::new("socketio-emit", SharedString::new_static("Emit"))
                            .style(ButtonStyle::Filled)
                            .start_icon(Icon::new(IconName::Send))
                            .disabled(!connected)
                            .tooltip(Tooltip::text("Emit the event on the open session"))
                            .on_click(cx.listener(|this, _event, _window, cx| this.emit(cx))),
                    ),
            )
            .child(Self::field_label("Arguments, in order"))
            .children(rows)
            .child(
                h_flex().child(
                    Button::new(
                        "socketio-add-argument",
                        SharedString::new_static("Add argument"),
                    )
                    .style(ButtonStyle::Subtle)
                    .start_icon(Icon::new(IconName::Plus))
                    .on_click(cx.listener(|this, _event, window, cx| {
                        this.add_argument(ComposerKind::Json, window, cx)
                    })),
                ),
            )
            .into_any_element()
    }

    fn render_listen_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let editor = cx.entity().downgrade();
        v_flex()
            .gap(DynamicSpacing::Base04.rems(cx))
            .pt(DynamicSpacing::Base06.rems(cx))
            .child(
                Toggle::new(
                    "socketio-all-events",
                    "Log all events",
                    ToggleState::from(self.draft.all_events),
                )
                .kind(ToggleKind::Switch)
                .on_change(move |state, _window, cx| {
                    if editor
                        .update(cx, |editor, cx| {
                            editor.set_all_events(state.is_selected(), cx)
                        })
                        .is_err()
                    {
                        // The tab closed under the click.
                    }
                }),
            )
            .child(Self::field_label(
                "Events to log when “Log all events” is off, comma-separated",
            ))
            .child(Self::boxed_field(&self.listen_input, window, cx))
            .into_any_element()
    }

    fn render_handshake_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let reason = self.auth_disabled_reason();
        v_flex()
            .gap(DynamicSpacing::Base04.rems(cx))
            .pt(DynamicSpacing::Base06.rems(cx))
            .child(Self::field_label("Socket.IO version"))
            .child(div().child(self.version_bar.clone()))
            .child(Self::field_label("Path"))
            .child(Self::boxed_field(&self.path_input, window, cx))
            .child(Self::field_label("Namespace"))
            .child(Self::boxed_field(&self.namespace_input, window, cx))
            .child(Self::field_label("Handshake timeout (ms)"))
            .child(Self::boxed_field(&self.timeout_input, window, cx))
            .child(Self::field_label("Auth payload (JSON object)"))
            .child(
                Self::bordered(self.auth_payload_input.clone(), cx)
                    .h(px_to_rems(96.))
                    .when(reason.is_some(), |field| field.opacity(0.5)),
            )
            .children(reason.map(|reason| {
                h_flex()
                    .id("socketio-auth-disabled-reason")
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .min_w_0()
                    .child(Icon::new(IconName::Info).color(Color::Muted))
                    .child(
                        div().min_w_0().child(
                            Label::new(reason)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                    )
            }))
            .into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.state.text();
        let (icon, color) = status_icon(&self.state);
        let text_selector = format!("{SOCKETIO_STATUS_SELECTOR}-{text}");
        let label = SharedString::from(text);
        h_flex()
            .id("socketio-status")
            .debug_selector(|| SOCKETIO_STATUS_SELECTOR.to_owned())
            .role(Role::Status)
            .aria_label(label.clone())
            .w_full()
            .min_w_0()
            .py(DynamicSpacing::Base02.rems(cx))
            .gap(DynamicSpacing::Base02.rems(cx))
            .child(Icon::new(icon).size(IconSize::Small).color(color))
            .child(
                div().min_w_0().debug_selector(move || text_selector).child(
                    Label::new(label)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate(),
                ),
            )
            .into_any_element()
    }
}

/// An empty field is "no timeout of its own"; anything else must be whole milliseconds.
fn parse_timeout(text: &str) -> Result<Option<u64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse().map(Some).map_err(|_| text.to_string())
}

trait LiveSession {
    fn is_live_session(&self) -> bool;
}

impl LiveSession for ConnectionState {
    fn is_live_session(&self) -> bool {
        matches!(self, Self::Connecting | Self::Connected { .. })
    }
}

/// What a session needs from the editor, taken when Connect is pressed.
struct SessionInput {
    shape: HttpRequest,
    request: SocketIoRequest,
    scopes: Arc<ScopeStack>,
    sources: SecretSources,
    installation_key: Option<String>,
    /// The active environment's name, for the unset-variable message.
    environment: Option<String>,
}

/// The request ready for `connect_socketio`: variables and secrets resolved.
struct Opened {
    request: SocketIoRequest,
    settings: SendSettings,
    secrets: SecretValues,
}

/// Resolve the session's request off the foreground: `prepare` reads the keychain.
fn resolve_session(input: &SessionInput) -> Result<Opened, (InlineError, Option<PipelineError>)> {
    let mut dynamics = DynamicValues::new();
    let prepared = prepare(
        &input.shape,
        &[],
        &input.scopes,
        input.sources.store.as_ref(),
        input.sources.key_of.as_ref(),
        &mut dynamics,
    )
    .map_err(|error| {
        let inline = unset_variable_error(
            &error,
            &input.shape.url,
            &input.scopes,
            input.environment.as_deref(),
        )
        .unwrap_or_else(|| pipeline_inline_error(&error));
        (inline, Some(error))
    })?;
    let mut resolve = |template: &str| {
        variables::resolve(template, &input.scopes, &mut dynamics)
            .map(|resolved| resolved.text)
            .map_err(|error| (resolve_inline_error(&error.to_string()), None))
    };
    let path = resolve(&input.request.path)?;
    let namespace = resolve(&input.request.namespace)?;
    let auth_payload = resolve(&input.request.auth_payload)?;
    let resolved = prepared.resolved;
    let headers = resolved
        .headers
        .into_iter()
        .map(|header| KeyValue {
            key: header.name,
            value: Some(header.value),
            description: None,
            enabled: true,
            extra: BTreeMap::new(),
        })
        .collect();
    Ok(Opened {
        request: SocketIoRequest {
            url: resolved.url.to_string(),
            path,
            namespace,
            headers,
            auth_payload,
            ..input.request.clone()
        },
        settings: resolved.settings,
        secrets: prepared.secrets_used,
    })
}

/// Resolve, connect and pump the session until it ends or the editor drops this task.
async fn run_session(
    this: WeakEntity<SocketIoEditor>,
    input: SessionInput,
    cx: &mut gpui::AsyncWindowContext,
) {
    let (input, opened) = cx
        .background_spawn(async move {
            let result = resolve_session(&input);
            (input, result)
        })
        .await;
    let opened = match opened {
        Ok(opened) => opened,
        Err((error, pipeline)) => {
            let shape = input.shape;
            update(&this, cx, move |editor, cx| {
                if let Some(pipeline) = &pipeline
                    && cx.try_global::<ConsoleStore>().is_some()
                {
                    record_session_error(PROTOCOL, Some(&shape), pipeline, cx);
                    editor.fail_inline(error, cx);
                } else {
                    editor.fail(error, &shape, cx);
                }
            });
            return;
        }
    };
    let Ok(runtime) = cx.update(|_window, cx| Tokio::handle(cx)) else {
        return;
    };
    let network = ConnectNetwork {
        settings: opened.settings,
        secret_store: Some(input.sources.store.clone()),
        runtime,
    };
    let secrets = opened.secrets;
    let mut recorder = SessionRecording::new(
        PROTOCOL,
        &opened.request.url,
        crate::session_history::socketio_history_shape(&input.shape, &input.request),
        secrets.clone(),
    )
    .recorded_in(input.installation_key.clone());
    let (handle, mut stream) = match connect_socketio_version(
        &opened.request,
        socketio_version_picker::version_of(&opened.request),
        network,
    ) {
        Ok(session) => session,
        Err(error) => {
            recorder.record(&SessionEvent::Error(SessionError {
                message: error.user_message(),
            }));
            let inline = InlineError {
                message: error.user_message(),
                fix: error.suggested_fix().to_string(),
            };
            update(&this, cx, move |editor, cx| {
                recorder.finish(cx);
                editor.fail_inline(inline, cx);
            });
            return;
        }
    };
    let fresh = cx.update(|window, cx| {
        this.update(cx, |editor, cx| {
            let (store, log) = SocketIoEditor::new_log(secrets.clone(), window, cx);
            editor.store = store;
            editor.log = log;
            editor.emitter = Some(SocketIoEmitter::new(handle.clone()));
            editor.handle = Some(handle);
            cx.notify();
        })
    });
    if !matches!(fresh, Ok(Ok(()))) {
        return;
    }
    loop {
        let Some(event) = stream.next().await else {
            update(&this, cx, |editor, cx| {
                if editor.state.is_live_session() {
                    editor.state = ConnectionState::Closed {
                        initiator: CloseInitiator::Lost,
                        code: None,
                        reason: String::new(),
                    };
                }
                editor.ended();
                cx.notify();
            });
            finish_recording(recorder, cx);
            return;
        };
        recorder.record(&event);
        update(&this, cx, |_editor, cx| recorder.publish(cx));
        // The filter is read per event, so listen-list edits apply to the open session.
        let shown = this
            .read_with(cx, |editor, _| editor.filter.accepts(&event))
            .unwrap_or(false);
        let state_change = state_of(&event);
        let ended = matches!(state_change, Some(ConnectionState::Closed { .. }));
        let inline = match &event {
            SessionEvent::Error(error) => Some(InlineError::session_preview(&error.message)),
            _ => None,
        };
        if shown {
            let prepared = Tokio::spawn(cx, {
                let secrets = secrets.clone();
                async move { SessionStore::prepare(event, &secrets).await }
            });
            match prepared.await {
                Ok(Ok(prepared)) => {
                    update(&this, cx, move |editor, cx| editor.on_event(prepared, cx))
                }
                Ok(Err(error)) => {
                    let message = format!("A message could not be kept in the log: {error}");
                    update(&this, cx, move |editor, cx| {
                        editor.inline_error = Some(InlineError {
                            message,
                            fix: String::new(),
                        });
                        cx.notify();
                    });
                }
                // The runtime shut down: the app is quitting.
                Err(_) => return,
            }
        }
        update(&this, cx, move |editor, cx| {
            if let Some(state) = state_change {
                editor.state = state;
            }
            if let Some(inline) = inline {
                editor.inline_error = Some(inline);
            }
            if ended {
                editor.ended();
            }
            cx.notify();
        });
        if ended {
            finish_recording(recorder, cx);
            return;
        }
    }
}

/// The connection state a session event moves the editor to.
fn state_of(event: &SessionEvent) -> Option<ConnectionState> {
    match event {
        SessionEvent::Connecting { .. } => Some(ConnectionState::Connecting),
        SessionEvent::Connected { .. } => Some(ConnectionState::Connected { protocol: None }),
        SessionEvent::Closed { reason } => Some(match reason {
            CloseReason::Client => ConnectionState::Closed {
                initiator: CloseInitiator::Client,
                code: None,
                reason: String::new(),
            },
            CloseReason::Server { code, reason } => ConnectionState::Closed {
                initiator: CloseInitiator::Server,
                code: *code,
                reason: reason.clone(),
            },
            CloseReason::Lost => ConnectionState::Closed {
                initiator: CloseInitiator::Lost,
                code: None,
                reason: String::new(),
            },
            CloseReason::Refused { status } => ConnectionState::Closed {
                initiator: CloseInitiator::Refused,
                code: Some(*status),
                reason: String::new(),
            },
        }),
        _ => None,
    }
}

/// Leave the session's one Console entry and one History row — even when its tab
/// already closed: the row was written on connect and must not stay `open`.
fn finish_recording(recorder: SessionRecording, cx: &mut AsyncApp) {
    cx.update(move |cx| recorder.finish(cx));
}

/// Run `change` on the editor if the tab is still open.
fn update(
    this: &WeakEntity<SocketIoEditor>,
    cx: &mut AsyncApp,
    change: impl FnOnce(&mut SocketIoEditor, &mut Context<SocketIoEditor>),
) {
    if this.update(cx, change).is_err() {
        // The tab closed; its session goes with it.
    }
}

impl SavesToFile for SocketIoEditor {
    fn draft_request(&self) -> Request {
        Request::SocketIo(self.draft.clone())
    }

    fn draft_name(&self) -> String {
        self.draft.name.clone()
    }

    fn name_changed(&self) -> bool {
        self.draft.name != self.saved.name
    }

    fn save_root(&self) -> Option<PathBuf> {
        self.save_root.clone()
    }

    fn set_save_root(&mut self, root: Option<PathBuf>) {
        self.save_root = root;
    }

    fn had_file_in(&self) -> Option<PathBuf> {
        self.had_file_in.clone()
    }

    /// No up-front refusal, like the WebSocket tab: every save asks the disk.
    fn refusal(&self) -> Option<String> {
        None
    }

    fn mark_gone(&mut self, cx: &mut Context<Self>) {
        self.file_gone = true;
        cx.notify();
    }

    fn adopt_written(
        &mut self,
        written: Request,
        window_handle: AnyWindowHandle,
        save_again: bool,
        cx: &mut Context<Self>,
    ) {
        let Request::SocketIo(written) = written else {
            return;
        };
        if self.draft.name == self.saved.name && self.draft.name != written.name {
            self.draft.name = written.name.clone();
        }
        self.saved = written;
        if self.save_root.is_some() {
            self.had_file_in = self.save_root.clone();
        }
        self.file_gone = false;
        cx.notify();
        if save_again && self.draft != self.saved {
            start_save(self, window_handle, cx);
        }
    }
}

impl Focusable for SocketIoEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl workspace::Item for SocketIoEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        let state = match self.state {
            ConnectionState::Idle => None,
            ConnectionState::Connecting => Some("connecting"),
            ConnectionState::Connected { .. } => Some("connected"),
            ConnectionState::Closed { .. } => Some("closed"),
            ConnectionState::Failed => Some("failed"),
        };
        match state {
            Some(state) => format!("{} · {state}", self.draft.name).into(),
            None => self.draft.name.clone().into(),
        }
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        self.draft != self.saved
    }

    /// Wrapped under [`DRAFT_KEY`] with the tab's binding ([`restore_item_kind`]).
    fn serialize_draft(&self, _cx: &App) -> Option<String> {
        self.binding.serialize(DRAFT_KEY, &self.draft)
    }

    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        Some(self.draft.id.to_string().into())
    }

    /// Quick open's row for this tab: the kind badge and the URL that tells same-named
    /// drafts apart (REQ-UI-05).
    fn search_summary(&self, _cx: &App) -> Option<workspace::SearchSummary> {
        Some(workspace::SearchSummary {
            badge: SharedString::new_static(RequestKind::SocketIo.label()),
            url: self.draft.url.clone().into(),
        })
    }
}

impl Render for SocketIoEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab: AnyElement = match self.active_tab {
            LISTEN_TAB_INDEX => self.render_listen_tab(window, cx),
            HEADERS_TAB_INDEX => self.headers.clone().into_any_element(),
            HANDSHAKE_TAB_INDEX => self.render_handshake_tab(window, cx),
            _ => self.render_message_tab(window, cx),
        };
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .key_context(REQUEST_EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::handle_focus_url_bar))
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(crate::response_split::request_response_split(
                &self.split_focus,
                v_flex()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .px(DynamicSpacing::Base12.rems(cx))
                    .pt(DynamicSpacing::Base12.rems(cx))
                    .pb(DynamicSpacing::Base08.rems(cx))
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .child(self.render_url_row(cx))
                    .children(self.render_inline_error(cx))
                    .children(render_notice(
                        self.binding.workspace_connect(),
                        cx.listener(|editor, _event, window, cx| {
                            editor.connect_workspace(window, cx)
                        }),
                    ))
                    .child(
                        div()
                            .border_b_1()
                            .border_color(cx.theme().colors().border_variant)
                            .child(self.tab_bar.clone()),
                    )
                    // Where each `{{variable}}` resolves from (`variable_line`), under
                    // the strip as on an HTTP tab.
                    .children(self.render_line(cx))
                    .child(div().flex_1().min_h_0().min_w_0().child(tab))
                    .into_any_element(),
                v_flex()
                    .size_full()
                    .min_h_0()
                    .px(DynamicSpacing::Base12.rems(cx))
                    .child(self.render_status(cx))
                    .child(v_flex().flex_1().min_h_0().child(self.log.clone()))
                    .into_any_element(),
                cx,
            ))
    }
}

/// A fresh Socket.IO draft, as `NewSocketIoRequest` opens it.
pub(crate) fn fresh_socketio_request() -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: String::from(NEW_REQUEST_NAME),
        url: String::new(),
        path: String::from("/socket.io"),
        namespace: String::from("/"),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Register `NewSocketIoRequest` and the Socket.IO opener (tree and quick open).
pub fn init(cx: &mut App) {
    cx.on_action(open_new_socketio_request);
    register_opener(RequestKind::SocketIo, open_socketio, cx);
}

/// `NewSocketIoRequest`: a fresh Socket.IO tab with the cursor in its URL field.
fn open_new_socketio_request(_: &NewSocketIoRequest, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |_root, window, cx| {
                if let Err(error) =
                    open_socketio(Request::SocketIo(fresh_socketio_request()), window, cx)
                {
                    crate::open_item::show_open_error(&error, window, cx);
                }
            })
            .is_err()
        {
            // The window closed between the keystroke and this callback.
        }
    });
}

/// Socket.IO's opener: the request's tab in the center pane, or the one already showing
/// it.
fn open_socketio(request: Request, window: &mut Window, cx: &mut App) -> Result<(), OpenItemError> {
    let Request::SocketIo(socketio) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let pane = workspace.read(cx).center_pane().clone();
    let open = pane.update(cx, |pane, cx| {
        pane.activate_item_with_persistent_id(&socketio.id.to_string(), cx)
    });
    if let Some(editor) = open.and_then(|view| view.downcast::<SocketIoEditor>().ok()) {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
        return Ok(());
    }
    let editor = cx.new(|cx| SocketIoEditor::new(socketio, window, cx));
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    Ok(())
}

/// The one key a Socket.IO tab's saved draft is wrapped under (`session_binding`).
const DRAFT_KEY: &str = "socketio_draft";

/// The item kind `workspace::Restore` rebuilds a saved Socket.IO tab through: the
/// draft [`workspace::Item::serialize_draft`] stored, under the id it was saved under,
/// with the binding it was saved with. Restored idle: no socket opens on relaunch.
pub fn restore_item_kind() -> workspace::ItemFactory {
    Arc::new(
        |item_id: &str, draft: Option<String>, window: &mut Window, cx: &mut App| {
            let (request, binding) =
                session_binding::draft_of::<SocketIoRequest>(draft.as_deref()?, DRAFT_KEY)?;
            if request.id.to_string() != item_id {
                return None;
            }
            // Set while the editor is built, so the scope wire's `observe_new` sees it.
            let editor = cx.new(|cx| SocketIoEditor {
                binding,
                ..SocketIoEditor::new(request, window, cx)
            });
            Some(Box::new(editor))
        },
    )
}

#[cfg(test)]
#[path = "socketio_editor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "socketio_console_tests.rs"]
mod console_tests;

impl VariableLineHost for SocketIoEditor {
    fn line(&self) -> &VariableLine {
        &self.variable_line
    }

    fn line_mut(&mut self) -> &mut VariableLine {
        &mut self.variable_line
    }

    fn line_inputs(&self) -> LineInputs<'_> {
        LineInputs {
            request: Cow::Owned(http_shape(&self.draft)),
            extra: vec![
                &self.draft.path,
                &self.draft.namespace,
                &self.draft.auth_payload,
            ],
            scopes: &self.scopes,
            sources: &self.secret_sources,
            connect: self.binding.workspace_connect(),
        }
    }
}

/// The status line's icon: a session that failed, was lost or was refused its upgrade
/// warns; a normal close is a muted check.
fn status_icon(state: &ConnectionState) -> (IconName, Color) {
    match state {
        ConnectionState::Connecting => (IconName::LoaderCircle, Color::Accent),
        ConnectionState::Connected { .. } => (IconName::CircleCheck, Color::Success),
        ConnectionState::Failed
        | ConnectionState::Closed {
            initiator: CloseInitiator::Lost | CloseInitiator::Refused,
            ..
        } => (IconName::CircleAlert, Color::Warning),
        _ => (IconName::CircleCheck, Color::Muted),
    }
}

#[cfg(test)]
#[path = "socketio_status_icon_tests.rs"]
mod status_icon_tests;
