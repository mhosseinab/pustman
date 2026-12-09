//! The WebSocket request tab (PRD REQ-WS-01..05): a [`WebSocketEditor`] item holding a
//! [`WebSocketRequest`] draft. The request side reuses the HTTP editor's pieces — the
//! [`UrlBar`]'s URL field, the [`Params`], [`Headers`] and [`AuthTab`] tabs — and adds a
//! Subprotocols field, the message composer (Text, JSON, or Binary as Base64 or hex) and
//! the close code and reason. The response side is the shared Message log
//! ([`SessionLog`] over a [`SessionStore`]) under a status line.
//!
//! - The session runs on a stored [`Task`] (`session`): Disconnect closes it with the
//!   code and reason, and closing the tab drops the task, whose [`FrameSession`] drop
//!   closes the socket (`websocket_client::connect`).
//! - The connection state shows in the tab title and the status line: connecting,
//!   connected (with the negotiated subprotocol), closed with its code and reason, lost.
//! - Errors — a request that does not resolve, an auth kind sessions cannot send, a
//!   refused upgrade (`UpgradeRefused`), an invalid composed message or close code —
//!   show inline under the URL row, and every session leaves one Console entry
//!   ([`SessionRecorder`]); a failure before the session opened leaves one too.
//! - `workspace::Save` writes a `.websocket.json` item through the shared save path
//!   (`save::save_tab`); the editor answers the action on its own key context.
//!
//! `Decision:` `{{variables}}`, secrets and auth go through `http_engine::prepare` on an
//! HTTP-shaped copy of the request ([`http_shape`]) — the HTTP send's own order, so an
//! unset secret is never sent — and the session connects with the resolved URL and
//! headers and `Auth::None`, since prepare already applied Basic, Bearer or API key.
//! The auth kinds a session cannot carry (Digest, OAuth 2.0, signatures) are refused
//! before prepare, with `websocket_client`'s wording. Subprotocols resolve their
//! `{{variables}}` with `variables::resolve`.
//!
//! `Decision:` each Connect starts a fresh log whose store masks the secrets that
//! session substituted (`SessionStore` takes its secrets at construction).
//!
//! `Decision:` ping and pong are hidden until "Show ping/pong" is on: while it is off
//! they are counted (the status line says how many) and not stored, so the log and its
//! memory budget hold data frames only; turning it on logs them from then on.
//!
//! Layout (Figma page 105:22, "WebSocket editor v2"): the shared [`UrlBar`] with "WS"
//! in its method slot and Connect / Disconnect in the Send slot; the request tab strip
//! with a "Saved · N" button at its end (the saved-messages popover); the composer
//! filling the Message tab with its footer (format, Beautify, Save, the Send keycap and
//! Send); the status line ("Messages", the connection chip, a summary) over the Message
//! log's compact toolbar. Disconnect opens a popover with the close code and reason,
//! prefilled from the Settings tab's Closing defaults; Enter confirms, Escape cancels.
//!
//! `Decision:` the close defaults live in the tab while it is open, as the close fields
//! did; they are not written into the request (the workspace format has no key for
//! them), so this layout change changes nothing on disk.
//!
//! `Decision:` each event is redacted (and, over 1 MB, spilled) by
//! [`SessionStore::prepare`] on the tokio runtime, one event at a time; a WebSocket
//! session is interactive, so the event-stream view's batching is not needed here.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use api_model::{
    Auth, Body, CloseReason, EffectiveAuth, HttpRequest, ItemId, KeyValue, Method, Request,
    RequestSettings, SecretValues, SessionError, SessionEvent, WebSocketRequest, effective_auth,
};
use console::ConsoleStore;
use console::record_session_error;
use console::session_entry::SessionRecorder;
use futures::channel::mpsc;
use futures::future::Either;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, AsyncApp, Context, ElementId, Entity,
    FocusHandle, Focusable, IntoElement, ParentElement, Render, Role, SharedString, Subscription,
    Task, WeakEntity, Window,
};
use gpui_tokio::Tokio;
use http_engine::{AppliedAuth, PipelineError, SendSettings, prepare};
use pustman_actions::request::FocusUrlBar;
use pustman_actions::workspace::{NewWebSocketRequest, Save};
use response_viewer::session_log::SessionLog;
use response_viewer::session_store::SessionStore;
use text_input::{TextArea, TextInput, TextInputEvent};
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack};
use websocket_client::connect::ConnectNetwork;
use websocket_client::connection_settings::{WebSocketSettings, connect_with_settings};
use websocket_client::frames::{
    CloseInitiator, ComposeError, Composer, FrameEvent, FrameSession, compose,
};
use workspace::Workspace;

use pustman_actions::request;
use response_viewer::pretty::Formatter;
use ui::components::context_menu::ContextMenuEvent;

use crate::auth_tab::{AuthTab, AuthTabEvent};
use crate::headers::{Headers, HeadersEvent};
use crate::open_item::{OpenItemError, RequestKind, register_opener};
use crate::params::{Params, ParamsEvent};
use crate::save::{SavesToFile, file_in, save_tab, start_save, window_root};
use crate::saved_messages::{SavedMessages, SavedMessagesEvent, composer_kind, saved_message};
use crate::send::InlineError;
use crate::session_binding::{self, SessionBinding};
use crate::session_recording::SessionRecording;
use crate::url_bar::{UrlBar, UrlBarEvent};
use crate::variable_line::{LineInputs, VariableLine, VariableLineEntry, VariableLineHost};
use crate::websocket_editor::websocket_settings_tab::{
    CONTROL_COLUMN_WIDTH_PX, UNIT_WIDTH_PX, WebSocketSettingsTab, WebSocketSettingsTabEvent,
    setting_group, setting_row,
};
use crate::workspace_connect::{KeptUnbound, WorkspaceConnect, render_notice};
use crate::{HistoryOrigin, OpenedFromHistory, REQUEST_EDITOR_CONTEXT, SecretSources};

/// The protocol label the Console and History share for WebSocket sessions.
pub const PROTOCOL: &str = "websocket";

/// The debug selector of the inline error under the URL row.
pub const WEBSOCKET_INLINE_ERROR_SELECTOR: &str = "websocket-inline-error";

/// The debug selector of the status line; its text rides on a second selector,
/// `{WEBSOCKET_STATUS_SELECTOR}-{text}`.
pub const WEBSOCKET_STATUS_SELECTOR: &str = "websocket-status";

/// The close code the Disconnect fields start with: a normal closure.
const DEFAULT_CLOSE_CODE: &str = "1000";

/// The longest close reason a close frame carries, in bytes (RFC 6455 §5.5).
pub const MAX_CLOSE_REASON_BYTES: usize = 123;

/// Test hooks: the Disconnect popover, the saved-messages popover and the Save name
/// popover.
pub const DISCONNECT_POPOVER_SELECTOR: &str = "websocket-disconnect-popover";
pub const SAVED_POPOVER_SELECTOR: &str = "websocket-saved-popover";
pub const SETTINGS_CLOSING_SELECTOR: &str = "websocket-settings-closing";
pub const SAVE_NAME_POPOVER_SELECTOR: &str = "websocket-save-name-popover";
/// The composer toolbar and the editor under it.
pub const COMPOSER_TOOLBAR_SELECTOR: &str = "websocket-composer-toolbar";
pub const COMPOSER_EDITOR_SELECTOR: &str = "websocket-composer-editor";

/// The URL row's height: Connect and Disconnect stand on it like the HTTP Send.
const URL_ROW_HEIGHT_PX: f32 = 32.;
/// Popover widths (Figma 106:3138, 106:3760).
const DISCONNECT_POPOVER_WIDTH_PX: f32 = 300.;
const SAVED_POPOVER_WIDTH_PX: f32 = 300.;
const SAVE_NAME_POPOVER_WIDTH_PX: f32 = 260.;
/// The close code field's width (Figma: 72 px).
const CLOSE_CODE_WIDTH_PX: f32 = 72.;
/// The connection chip (Figma: 20 px high, radius 10, a 7 px dot).
const CHIP_HEIGHT_PX: f32 = 22.;
const CHIP_DOT_PX: f32 = 7.;
/// The footer's trigger height, which the format menu drops below.
const FOOTER_TRIGGER_HEIGHT_PX: f32 = 28.;
/// Popover and toolbar fields (Figma: 28 px, the HTTP body toolbar size).
const FIELD_HEIGHT_PX: f32 = 28.;
/// The gap between a trigger and the popover hung under it (Figma 106:3760).
const POPOVER_GAP_PX: f32 = 6.;
/// The popovers' row label column (\"Code\", \"Reason\").
const POPOVER_LABEL_WIDTH_PX: f32 = 56.;

/// The name a new WebSocket tab is born with.
const NEW_REQUEST_NAME: &str = "Untitled WebSocket Request";

/// The request tab strip, in order.
const MESSAGE_TAB_INDEX: usize = 0;
const PARAMS_TAB_INDEX: usize = 1;
const AUTH_TAB_INDEX: usize = 2;
const HEADERS_TAB_INDEX: usize = 3;
const SUBPROTOCOLS_TAB_INDEX: usize = 4;
pub(crate) const SETTINGS_TAB_INDEX: usize = 5;

/// What the composer sends its text as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerKind {
    #[default]
    Text,
    Json,
    Base64,
    Hex,
}

impl ComposerKind {
    pub(crate) const ALL: [Self; 4] = [Self::Text, Self::Json, Self::Base64, Self::Hex];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Json => "JSON",
            Self::Base64 => "Binary (Base64)",
            Self::Hex => "Binary (hex)",
        }
    }

    pub(crate) fn composer(self, text: String) -> Composer {
        match self {
            Self::Text => Composer::Text(text),
            Self::Json => Composer::Json(text),
            Self::Base64 => Composer::Base64(text),
            Self::Hex => Composer::Hex(text),
        }
    }
}

/// Where the session is in its life.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// No session yet.
    Idle,
    Connecting,
    Connected {
        protocol: Option<String>,
    },
    Closed {
        initiator: CloseInitiator,
        code: Option<u16>,
        reason: String,
    },
    /// The session never opened: the error is inline.
    Failed,
}

impl ConnectionState {
    /// The status line's text.
    pub fn text(&self) -> String {
        match self {
            Self::Idle => "Not connected".to_string(),
            Self::Connecting => "Connecting…".to_string(),
            Self::Connected { protocol: None } => "Connected".to_string(),
            Self::Connected {
                protocol: Some(protocol),
            } => format!("Connected ({protocol})"),
            Self::Closed {
                initiator: CloseInitiator::Lost,
                ..
            } => "Connection lost".to_string(),
            Self::Closed {
                initiator: CloseInitiator::Refused,
                code,
                ..
            } => match code {
                Some(status) => format!("Upgrade refused (HTTP {status})"),
                None => "Upgrade refused".to_string(),
            },
            Self::Closed {
                initiator,
                code,
                reason,
            } => {
                let by = match initiator {
                    CloseInitiator::Server => " by server",
                    _ => "",
                };
                let mut text = format!("Closed{by}");
                if let Some(code) = code {
                    text.push_str(&format!(" with code {code}"));
                }
                if !reason.is_empty() {
                    text.push_str(&format!(": {reason}"));
                }
                text
            }
            Self::Failed => "Connection failed".to_string(),
        }
    }

    fn is_live(&self) -> bool {
        matches!(self, Self::Connecting | Self::Connected { .. })
    }
}

/// What the editor asks the running session to do.
enum Command {
    Send(api_model::Message),
    Close { code: u16, reason: String },
}

/// One open WebSocket request.
pub struct WebSocketEditor {
    focus_handle: FocusHandle,
    draft: WebSocketRequest,
    /// The request as of the last save: the dirty dot compares against it.
    saved: WebSocketRequest,
    url_bar: Entity<UrlBar>,
    params: Entity<Params>,
    headers: Entity<Headers>,
    auth_tab: Entity<AuthTab>,
    subprotocols_input: Entity<TextInput>,
    composer_input: Entity<TextArea>,
    composer_kind: ComposerKind,
    /// The open format dropdown of the composer footer.
    format_menu: Option<Entity<ContextMenu>>,
    _format_menu_subscription: Option<Subscription>,
    format_focus: FocusHandle,
    beautify_task: Option<Task<()>>,
    saved_messages: Entity<SavedMessages>,
    /// The Disconnect popover's fields.
    close_code_input: Entity<TextInput>,
    close_reason_input: Entity<TextInput>,
    /// The Settings tab's Closing defaults the popover starts from.
    default_close_code_input: Entity<TextInput>,
    default_close_reason_input: Entity<TextInput>,
    disconnect_open: bool,
    connect_focus: FocusHandle,
    saved_open: bool,
    saved_button_focus: FocusHandle,
    naming_open: bool,
    save_button_focus: FocusHandle,
    /// When the open session connected (for the chip's clock) and its UTC time of day.
    connected_at: Option<(std::time::Instant, String)>,
    /// Redraws the chip's clock every second while connected.
    ticker: Option<Task<()>>,
    /// The data messages the log holds for this session, and their bytes.
    message_count: usize,
    message_bytes: u64,
    tab_bar: Entity<TabBar>,
    settings_tab: Entity<WebSocketSettingsTab>,
    active_tab: usize,
    state: ConnectionState,
    inline_error: Option<InlineError>,
    store: Entity<SessionStore>,
    log: Entity<SessionLog>,
    show_control: bool,
    /// Ping and pong frames received while they were hidden.
    hidden_control: usize,
    /// The running session; dropping it closes the socket.
    session: Option<Task<()>>,
    commands: Option<mpsc::UnboundedSender<Command>>,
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

/// The HTTP request the shared URL, Params, Headers and Auth pieces are built from, and
/// that `http_engine::prepare` resolves: a body-less `GET` of the same URL.
pub(crate) fn http_shape(request: &WebSocketRequest) -> HttpRequest {
    HttpRequest {
        id: request.id,
        name: request.name.clone(),
        method: Method::Get,
        url: request.url.clone(),
        params: request.params.clone(),
        path_variables: Vec::new(),
        headers: request.headers.clone(),
        body: Body::None,
        auth: request.auth.clone(),
        settings: request.settings.clone(),
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// The subprotocols field's text: the offered names, comma-separated.
fn subprotocols_text(subprotocols: &[String]) -> String {
    subprotocols.join(", ")
}

fn parse_subprotocols(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn single_line_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<WebSocketEditor>,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        TextInput::new(window, cx)
            .with_placeholder(SharedString::new_static(placeholder))
            // `field_box` around it is the one box and the one focus ring.
            .in_field_box()
    });
    input.read(cx).focus_handle(cx).tab_stop(true);
    input
}

impl WebSocketEditor {
    /// An editor for `request`; it starts clean and idle.
    pub fn new(request: WebSocketRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let had_file_in =
            file_in(&request.id, window_root(window, cx).as_deref(), cx).map(|file| file.root);
        let shape = http_shape(&request);
        let url_bar = cx.new(|cx| {
            UrlBar::new(Method::Get, request.url.clone(), window, cx).with_fixed_method("WS")
        });
        let params = cx.new(|cx| Params::new(&shape, url_bar.clone(), window, cx));
        let headers = cx.new(|cx| Headers::new(&shape, window, cx));
        let auth_tab = cx.new(|cx| AuthTab::new(&shape, window, cx));
        let subprotocols_input = single_line_input("e.g. graphql-ws, mqtt", window, cx);
        subprotocols_input.update(cx, |input, cx| {
            input.set_text(&subprotocols_text(&request.subprotocols), cx)
        });
        let composer_input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_content_font()
                .with_line_numbers(true)
                .with_placeholder("Compose a message")
        });
        composer_input.read(cx).focus_handle(cx).tab_stop(true);
        let close_code_input = single_line_input("Close code", window, cx);
        close_code_input.update(cx, |input, cx| input.set_text(DEFAULT_CLOSE_CODE, cx));
        let close_reason_input = single_line_input("Close reason", window, cx);
        let default_close_code_input = single_line_input("1000", window, cx);
        default_close_code_input.update(cx, |input, cx| input.set_text(DEFAULT_CLOSE_CODE, cx));
        let default_close_reason_input = single_line_input("No reason", window, cx);
        let tab_bar = cx.new(|cx| {
            TabBar::new(cx).section().with_tabs(
                [
                    ("websocket-tab-message", "Message"),
                    ("websocket-tab-params", "Params"),
                    ("websocket-tab-auth", "Auth"),
                    ("websocket-tab-headers", "Headers"),
                    ("websocket-tab-subprotocols", "Subprotocols"),
                    ("websocket-tab-settings", "Settings"),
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
        let saved_messages =
            cx.new(|cx| SavedMessages::new(request.saved_messages.clone(), window, cx));
        let settings_tab = cx.new(|cx| {
            WebSocketSettingsTab::new(
                WebSocketSettings::from_request_settings(request.settings.as_ref()),
                window,
                cx,
            )
        });
        let (store, log) = Self::new_log(SecretValues::new(), window, cx);
        {
            let editor = cx.weak_entity();
            log.update(cx, |log, cx| {
                log.set_control_frames(
                    false,
                    move |show, _window, cx| {
                        if editor
                            .update(cx, |editor, cx| editor.set_show_control_frames(show, cx))
                            .is_err()
                        {
                            // The tab closed under the click.
                        }
                    },
                    cx,
                )
            });
        }
        let subscriptions = vec![
            cx.subscribe_in(&settings_tab, window, Self::on_settings_tab_event),
            cx.subscribe_in(&url_bar, window, Self::on_url_bar_event),
            cx.subscribe_in(&params, window, Self::on_params_event),
            cx.subscribe_in(&headers, window, Self::on_headers_event),
            cx.subscribe_in(&auth_tab, window, Self::on_auth_tab_event),
            cx.subscribe_in(&subprotocols_input, window, Self::on_subprotocols_event),
            cx.subscribe_in(&tab_bar, window, Self::on_tab_bar_event),
            cx.subscribe_in(&saved_messages, window, Self::on_saved_messages_event),
            cx.subscribe_in(&close_code_input, window, Self::on_close_field_event),
            cx.subscribe_in(&close_reason_input, window, Self::on_close_field_event),
            cx.observe_global::<workspace::PaneSplits>(|_editor, cx| cx.notify()),
        ];
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            saved: request.clone(),
            draft: request,
            url_bar,
            params,
            headers,
            auth_tab,
            subprotocols_input,
            composer_input,
            composer_kind: ComposerKind::Text,
            format_menu: None,
            _format_menu_subscription: None,
            format_focus: cx.focus_handle().tab_stop(true),
            beautify_task: None,
            saved_messages,
            close_code_input,
            close_reason_input,
            default_close_code_input,
            default_close_reason_input,
            disconnect_open: false,
            connect_focus: cx.focus_handle().tab_stop(true),
            saved_open: false,
            saved_button_focus: cx.focus_handle().tab_stop(true),
            naming_open: false,
            save_button_focus: cx.focus_handle().tab_stop(true),
            connected_at: None,
            ticker: None,
            message_count: 0,
            message_bytes: 0,
            tab_bar,
            settings_tab,
            active_tab: MESSAGE_TAB_INDEX,
            state: ConnectionState::Idle,
            inline_error: None,
            store,
            log,
            show_control: false,
            hidden_control: 0,
            session: None,
            commands: None,
            scopes: Arc::new(ScopeStack::new()),
            variable_line: VariableLine::default(),
            secret_sources: SecretSources::default(),
            binding: SessionBinding::default(),
            save_root: None,
            had_file_in,
            file_gone: false,
            split_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    fn new_log(
        secrets: SecretValues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<SessionStore>, Entity<SessionLog>) {
        let store = cx.new(|_| SessionStore::new(secrets));
        let log = cx.new(|cx| {
            let mut log = SessionLog::new_in(store.clone(), window, cx);
            log.use_compact_toolbar(cx);
            log
        });
        (store, log)
    }

    /// Put the "Show ping/pong" switch in the log's Filter popover, as it is now.
    fn sync_control_switch(&self, cx: &mut Context<Self>) {
        let editor = cx.entity().downgrade();
        let shown = self.show_control;
        self.log.update(cx, |log, cx| {
            log.set_control_frames(
                shown,
                move |show, _window, cx| {
                    if editor
                        .update(cx, |editor, cx| editor.set_show_control_frames(show, cx))
                        .is_err()
                    {
                        // The tab closed under the click.
                    }
                },
                cx,
            )
        });
    }

    pub fn draft(&self) -> &WebSocketRequest {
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

    pub fn composer_input(&self) -> &Entity<TextArea> {
        &self.composer_input
    }

    pub fn saved_messages(&self) -> &Entity<SavedMessages> {
        &self.saved_messages
    }

    pub fn close_code_input(&self) -> &Entity<TextInput> {
        &self.close_code_input
    }

    pub fn close_reason_input(&self) -> &Entity<TextInput> {
        &self.close_reason_input
    }

    pub fn subprotocols_input(&self) -> &Entity<TextInput> {
        &self.subprotocols_input
    }

    pub fn shows_control_frames(&self) -> bool {
        self.show_control
    }

    /// Ping and pong frames received while they were hidden.
    pub fn hidden_control_frames(&self) -> usize {
        self.hidden_control
    }

    pub fn set_scopes(&mut self, scopes: ScopeStack, cx: &mut Context<Self>) {
        self.scopes = Arc::new(scopes);
        let scopes = self.scopes.clone();
        self.url_bar
            .update(cx, |bar, cx| bar.set_scopes(scopes.clone(), cx));
        self.params
            .update(cx, |params, cx| params.set_scopes(scopes.clone(), cx));
        self.headers
            .update(cx, |headers, cx| headers.set_scopes(scopes.clone(), cx));
        self.auth_tab
            .update(cx, |tab, cx| tab.set_scopes(scopes.clone(), cx));

        self.refresh_line(cx);
    }

    /// The active environment's display name (the app's scope wire sets it beside the
    /// scopes): the variable line and the Auth tab's "Use variable" menu name sources by it.
    pub fn set_environment_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.variable_line.set_environment_name(name.clone()) {
            self.auth_tab
                .update(cx, |tab, cx| tab.set_environment_name(name, cx));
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
        request: WebSocketRequest,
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
        request: WebSocketRequest,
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

    pub fn set_composer_kind(&mut self, kind: ComposerKind, cx: &mut Context<Self>) {
        self.composer_kind = kind;
        cx.notify();
    }

    pub fn composer_kind(&self) -> ComposerKind {
        self.composer_kind
    }

    /// Show or hide received ping and pong frames from now on.
    pub fn set_show_control_frames(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_control = show;
        self.sync_control_switch(cx);
        cx.notify();
    }

    /// The Settings tab's default close code and reason, which the Disconnect popover
    /// starts from.
    pub fn default_close_code_input(&self) -> &Entity<TextInput> {
        &self.default_close_code_input
    }

    pub fn default_close_reason_input(&self) -> &Entity<TextInput> {
        &self.default_close_reason_input
    }

    pub fn is_disconnect_open(&self) -> bool {
        self.disconnect_open
    }

    pub fn is_saved_open(&self) -> bool {
        self.saved_open
    }

    pub fn is_naming_open(&self) -> bool {
        self.naming_open
    }

    /// Open the Disconnect popover with the Settings tab's close defaults in its fields
    /// and focus on the code.
    pub fn open_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.is_live() {
            return;
        }
        let code = self.default_close_code_input.read(cx).text();
        let reason = self.default_close_reason_input.read(cx).text();
        self.close_code_input
            .update(cx, |input, cx| input.set_text(&code, cx));
        self.close_reason_input
            .update(cx, |input, cx| input.set_text(&reason, cx));
        self.disconnect_open = true;
        let focus = self.close_code_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Close the Disconnect popover without closing the session.
    pub fn cancel_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disconnect_open {
            self.disconnect_open = false;
            window.focus(&self.connect_focus, cx);
            cx.notify();
        }
    }

    /// Open or close the saved-messages popover; open, the list has focus.
    pub fn toggle_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved_open {
            self.close_saved(window, cx);
        } else {
            self.saved_open = true;
            let focus = self.saved_messages.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    fn close_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saved_open = false;
        self.saved_messages.update(cx, |list, cx| list.dismiss(cx));
        window.focus(&self.saved_button_focus, cx);
        cx.notify();
    }

    /// Open the composer's Save popover with focus in its name field.
    pub fn open_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming_open = true;
        let focus = self
            .saved_messages
            .read(cx)
            .name_input()
            .read(cx)
            .focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn cancel_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming_open = false;
        self.saved_messages
            .update(cx, |list, cx| list.clear_error(cx));
        window.focus(&self.save_button_focus, cx);
        cx.notify();
    }

    /// Format the composer's JSON (Beautify), off the foreground; a document that does
    /// not parse stays as it is and the inline error says why.
    pub fn beautify(&mut self, cx: &mut Context<Self>) {
        let text = self.composer_input.read(cx).text();
        self.beautify_task = Some(cx.spawn(async move |this, cx| {
            let to_format = text.clone();
            let outcome = cx
                .background_spawn(async move { Formatter::Json.format(to_format.as_bytes()) })
                .await;
            if let Err(_released) = this.update(cx, |editor, cx| {
                // Typing since the click wins over the formatted text.
                if editor.composer_input.read(cx).text() != text {
                    return;
                }
                match outcome {
                    Ok(formatted) => {
                        if formatted != text {
                            editor
                                .composer_input
                                .update(cx, |area, cx| area.set_text(&formatted, cx));
                        }
                    }
                    Err(error) => {
                        editor.inline_error = Some(InlineError {
                            message: format!("Beautify could not format this message: {error}."),
                            fix: String::new(),
                        });
                    }
                }
                cx.notify();
            }) {
                // The tab closed while it formatted.
            }
        }));
    }

    fn open_format_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.format_menu.is_some() {
            return;
        }
        let editor = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            for kind in ComposerKind::ALL {
                let editor = editor.clone();
                menu = menu.entry(kind.label(), move |_event, _window, cx| {
                    if editor
                        .update(cx, |editor, cx| editor.set_composer_kind(kind, cx))
                        .is_err()
                    {
                        // The tab closed while the menu was open.
                    }
                });
            }
            menu
        });
        self._format_menu_subscription = Some(cx.subscribe_in(
            &menu,
            window,
            |editor, _menu, event: &ContextMenuEvent, window, cx| {
                if *event == ContextMenuEvent::Dismissed {
                    editor.format_menu = None;
                    editor._format_menu_subscription = None;
                    window.focus(&editor.format_focus, cx);
                    cx.notify();
                }
            },
        ));
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.format_menu = Some(menu);
        cx.notify();
    }

    /// Enter in the Disconnect popover's fields confirms it.
    fn on_close_field_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event == TextInputEvent::Submitted && self.disconnect_open {
            self.disconnect(cx);
            if !self.disconnect_open {
                window.focus(&self.connect_focus, cx);
            }
        }
    }

    /// Move the editor to `state`: the chip's clock starts on connect and stops after.
    fn set_state(&mut self, state: ConnectionState, cx: &mut Context<Self>) {
        let connected = matches!(state, ConnectionState::Connected { .. });
        if connected && self.connected_at.is_none() {
            let now = time::OffsetDateTime::now_utc();
            let clock = format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second());
            self.connected_at = Some((std::time::Instant::now(), clock));
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    if this.update(cx, |_editor, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        if !connected {
            self.ticker = None;
        }
        if !state.is_live() {
            self.disconnect_open = false;
        }
        self.state = state;
    }

    fn on_url_bar_event(
        &mut self,
        _url_bar: &Entity<UrlBar>,
        event: &UrlBarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != UrlBarEvent::UrlChanged {
            return;
        }
        let url = self.url_bar.read(cx).url(cx);
        self.params
            .update(cx, |params, cx| params.url_changed(&url, window, cx));
        self.auth_tab
            .update(cx, |tab, cx| tab.set_request_url(&url, cx));
        self.draft.url = url;
        self.edited(cx);
    }

    fn on_params_event(
        &mut self,
        _params: &Entity<Params>,
        event: &ParamsEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ParamsEvent::RowsChanged => self.draft.params = self.params.read(cx).query_rows(cx),
        }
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

    fn on_auth_tab_event(
        &mut self,
        _auth_tab: &Entity<AuthTab>,
        event: &AuthTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AuthTabEvent::AuthChanged => self.draft.auth = self.auth_tab.read(cx).auth(),
            // A session cannot run an OAuth 2.0 exchange; Connect refuses that kind.
            AuthTabEvent::OAuth2Token(_) => {
                self.inline_error = Some(unsupported_auth_error());
                cx.notify();
                return;
            }
        }
        self.edited(cx);
    }

    fn on_subprotocols_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let subprotocols = parse_subprotocols(&self.subprotocols_input.read(cx).text());
        if subprotocols != self.draft.subprotocols {
            self.draft.subprotocols = subprotocols;
            self.edited(cx);
        }
    }

    /// The Settings tab saved new connection settings: write them into the draft's
    /// settings. All-inherit settings on a request saved without any drop back to none,
    /// so undoing every edit leaves the request clean.
    fn on_settings_tab_event(
        &mut self,
        _tab: &Entity<WebSocketSettingsTab>,
        event: &WebSocketSettingsTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let WebSocketSettingsTabEvent::Changed(settings) = event;
        self.apply_websocket_settings(*settings, cx);
    }

    fn apply_websocket_settings(&mut self, settings: WebSocketSettings, cx: &mut Context<Self>) {
        if websocket_settings_of(&self.draft) == settings {
            return;
        }
        let had_settings = self.saved.settings.is_some();
        let mut request_settings = self.draft.settings.clone().unwrap_or_default();
        settings.save_to(&mut request_settings);
        self.draft.settings = (had_settings || request_settings != RequestSettings::default())
            .then_some(request_settings);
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
            if self.active_tab == SETTINGS_TAB_INDEX {
                self.flush_settings_tab(cx);
            }
            self.active_tab = index;
            cx.notify();
        }
    }

    /// Save every Settings field's typed text into the draft now, so leaving the tab or
    /// connecting never depends on a blur that has not happened yet.
    fn flush_settings_tab(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings_tab.update(cx, |tab, cx| {
            tab.commit_all(cx);
            tab.settings()
        });
        self.apply_websocket_settings(settings, cx);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if !self.state.is_live() {
            self.inline_error = None;
        }
        let shape = http_shape(&self.draft);
        self.headers
            .update(cx, |headers, cx| headers.draft_changed(&shape, cx));
        self.refresh_line(cx);
        cx.notify();
    }

    fn auth_ancestors(&self, cx: &App) -> Vec<Auth> {
        self.auth_tab
            .read(cx)
            .parents()
            .iter()
            .map(|(_, auth)| auth.clone())
            .collect()
    }

    /// Open the session the draft describes, in a fresh log. Does nothing while one is
    /// open or opening.
    pub fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_live() {
            return;
        }
        self.flush_settings_tab(cx);
        self.inline_error = None;
        self.hidden_control = 0;
        let shape = http_shape(&self.draft);
        let ancestors = self.auth_ancestors(cx);
        {
            let mut chain = vec![&shape.auth];
            chain.extend(ancestors.iter());
            let (effective, _source) = effective_auth(&chain);
            if !matches!(
                effective,
                EffectiveAuth::None
                    | EffectiveAuth::Basic { .. }
                    | EffectiveAuth::Bearer { .. }
                    | EffectiveAuth::ApiKey { .. }
            ) {
                self.fail(unsupported_auth_error(), &shape, cx);
                return;
            }
        }
        let (commands_tx, commands_rx) = mpsc::unbounded();
        self.commands = Some(commands_tx);
        self.connected_at = None;
        self.message_count = 0;
        self.message_bytes = 0;
        self.set_state(ConnectionState::Connecting, cx);
        let input = SessionInput {
            shape,
            ancestors,
            scopes: self.scopes.clone(),
            sources: self.secret_sources.clone(),
            installation_key: self.binding.installation_key().map(str::to_owned),
            environment: self.variable_line.environment_name().map(str::to_owned),
            subprotocols: self.draft.subprotocols.clone(),
            websocket_settings: websocket_settings_of(&self.draft),
            name: self.draft.name.clone(),
            id: self.draft.id,
        };
        self.session = Some(cx.spawn_in(window, async move |this, cx| {
            run_session(this, input, commands_rx, cx).await;
        }));
        cx.notify();
    }

    /// Close the open session with the close fields' code and reason.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        let code_text = self.close_code_input.read(cx).text();
        let reason = self.close_reason_input.read(cx).text();
        let Ok(code) = code_text.trim().parse::<u16>() else {
            self.inline_error = Some(InlineError {
                message: format!("“{}” is not a close code.", code_text.trim()),
                fix: "Use 1000-1003, 1007-1014 or 3000-4999.".to_string(),
            });
            cx.notify();
            return;
        };
        if !self.state.is_live() {
            return;
        }
        self.disconnect_open = false;
        self.command(Command::Close { code, reason }, cx);
    }

    /// Send the composer's text as its chosen kind on the open session.
    pub fn send_message(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, ConnectionState::Connected { .. }) {
            self.inline_error = Some(InlineError {
                message: "The message was not sent: the session is not connected.".to_string(),
                fix: "Connect first, then send.".to_string(),
            });
            cx.notify();
            return;
        }
        let text = self.composer_input.read(cx).text();
        self.send_composed(self.composer_kind, text, cx);
    }

    /// Save the composer's message under `name` in the request's saved messages.
    pub fn save_composed_message(&mut self, name: &str, cx: &mut Context<Self>) {
        let message = saved_message(
            name,
            self.composer_kind,
            self.composer_input.read(cx).text(),
        );
        self.saved_messages
            .update(cx, |list, cx| list.save(message, cx));
    }

    fn on_saved_messages_event(
        &mut self,
        _list: &Entity<SavedMessages>,
        event: &SavedMessagesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SavedMessagesEvent::SaveComposed { name } => {
                self.save_composed_message(name, cx);
                if self.naming_open {
                    self.naming_open = false;
                    window.focus(&self.save_button_focus, cx);
                }
            }
            SavedMessagesEvent::Load(message) => {
                self.composer_kind = composer_kind(message);
                let payload = message.payload.clone();
                self.composer_input
                    .update(cx, |area, cx| area.set_text(&payload, cx));
                cx.notify();
            }
            SavedMessagesEvent::Dismissed => self.close_saved(window, cx),
            SavedMessagesEvent::Send(message) => {
                if !matches!(self.state, ConnectionState::Connected { .. }) {
                    self.send_message(cx);
                    return;
                }
                self.send_composed(composer_kind(message), message.payload.clone(), cx);
            }
            SavedMessagesEvent::Changed(messages) => {
                self.draft.saved_messages = messages.clone();
                self.edited(cx);
            }
        }
    }

    fn send_composed(&mut self, kind: ComposerKind, text: String, cx: &mut Context<Self>) {
        match compose(&kind.composer(text)) {
            Ok(message) => {
                self.inline_error = None;
                self.command(Command::Send(message), cx);
            }
            Err(error) => self.show_compose_error(&error, cx),
        }
    }

    fn command(&mut self, command: Command, cx: &mut Context<Self>) {
        let delivered = self
            .commands
            .as_ref()
            .is_some_and(|commands| commands.unbounded_send(command).is_ok());
        if !delivered {
            self.inline_error = Some(InlineError {
                message: "The session already ended.".to_string(),
                fix: "Connect again.".to_string(),
            });
        }
        cx.notify();
    }

    fn show_compose_error(&mut self, error: &ComposeError, cx: &mut Context<Self>) {
        self.inline_error = Some(InlineError {
            message: error.to_string(),
            fix: String::new(),
        });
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
        self.set_state(ConnectionState::Failed, cx);
        self.commands = None;
        self.session = None;
        cx.notify();
    }

    /// Store one event of the running session.
    fn on_frame(
        &mut self,
        prepared: response_viewer::session_store::PreparedEvent,
        cx: &mut Context<Self>,
    ) {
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

    /// The HTTP URL row: the shared [`UrlBar`] ("WS" in the method slot), then Connect
    /// or Disconnect in the Send slot, the Disconnect popover hung from it.
    fn render_url_row(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let live = self.state.is_live();
        let connect = Button::new(
            "websocket-connect",
            SharedString::new_static(if live { "Disconnect" } else { "Connect" }),
        )
        .style(if live {
            ButtonStyle::Outlined
        } else {
            ButtonStyle::Filled
        })
        .size(ButtonSize::Large)
        .aria_expanded(self.disconnect_open)
        .tooltip(
            Tooltip::text(if live {
                "Close the session with a close code and reason"
            } else {
                "Open the WebSocket session"
            })
            .hidden(self.disconnect_open),
        )
        .focus_handle(self.connect_focus.clone())
        .on_click(cx.listener(|this, _event, window, cx| {
            if this.state.is_live() {
                if this.disconnect_open {
                    this.cancel_disconnect(window, cx);
                } else {
                    this.open_disconnect(window, cx);
                }
            } else {
                this.connect(window, cx);
            }
        }));
        h_flex()
            .items_start()
            .gap(DynamicSpacing::Base08.rems(cx))
            .min_w_0()
            .child(div().flex_1().min_w_0().child(self.url_bar.clone()))
            .child(
                div()
                    .flex_none()
                    .relative()
                    .child(connect)
                    .children(self.disconnect_open.then(|| {
                        hang_at_end(
                            self.render_disconnect_popover(window, cx),
                            URL_ROW_HEIGHT_PX,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_disconnect_popover(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let code_text = self.close_code_input.read(cx).text();
        let meaning = close_code_meaning(code_text.trim());
        let reason_bytes = self.close_reason_input.read(cx).text().len();
        let too_long = reason_bytes > MAX_CLOSE_REASON_BYTES;
        v_flex()
            .id("websocket-disconnect-popover")
            .debug_selector(|| DISCONNECT_POPOVER_SELECTOR.to_owned())
            .role(Role::Dialog)
            .aria_label(SharedString::new_static("Close connection"))
            .w(px_to_rems(DISCONNECT_POPOVER_WIDTH_PX))
            .font_ui(cx)
            .elevation_2(cx)
            .occlude()
            .rounded_sm()
            .mt(px_to_rems(POPOVER_GAP_PX))
            .p(DynamicSpacing::Base12.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.cancel_disconnect(window, cx);
                }
            }))
            .on_mouse_down_out(
                cx.listener(|this, _event, window, cx| this.cancel_disconnect(window, cx)),
            )
            .child(
                Label::new(SharedString::new_static("Close connection"))
                    .weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .items_center()
                    .child(popover_row_label("Code"))
                    .child(
                        div()
                            .flex_none()
                            .w(px_to_rems(CLOSE_CODE_WIDTH_PX))
                            .child(framed_input(&self.close_code_input, window, cx)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(SharedString::new_static(meaning))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .items_center()
                    .child(popover_row_label("Reason"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(framed_input(&self.close_reason_input, window, cx)),
                    ),
            )
            .child(
                Label::new(SharedString::from(format!(
                    "Defaults come from the Settings tab · {reason_bytes}/{MAX_CLOSE_REASON_BYTES} bytes{}",
                    if too_long { " — too long" } else { "" }
                )))
                .size(LabelSize::XSmall)
                .color(if too_long { Color::Error } else { Color::Muted }),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .child(
                        Button::new("websocket-disconnect-cancel", "Cancel")
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.cancel_disconnect(window, cx)
                            })),
                    )
                    .child(
                        Button::new("websocket-disconnect-confirm", "Disconnect")
                            .style(ButtonStyle::Tinted(TintColor::Error))
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.disconnect(cx);
                                if !this.disconnect_open {
                                    window.focus(&this.connect_focus, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_inline_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let error = self.inline_error.as_ref()?;
        Some(
            v_flex()
                .id(ElementId::Name(SharedString::new_static(
                    WEBSOCKET_INLINE_ERROR_SELECTOR,
                )))
                .debug_selector(|| WEBSOCKET_INLINE_ERROR_SELECTOR.to_string())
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

    /// The request tab strip with "Saved · N" at its end, the saved-messages popover
    /// hung from it.
    fn render_tab_strip(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let count = self.saved_messages.read(cx).messages().len();
        // Focus inside the list keeps it on screen: the keyboard never lands on a
        // list that is not drawn.
        let open = self.saved_open
            || self
                .saved_messages
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx);
        let saved = Button::new(
            "websocket-saved-button",
            SharedString::from(format!("Saved · {count}")),
        )
        .style(ButtonStyle::Subtle)
        .size(ButtonSize::Compact)
        .start_icon(Icon::new(IconName::Book).size(IconSize::Small))
        .aria_expanded(open)
        .tooltip(Tooltip::text("Saved messages: load, send, rename or delete").hidden(open))
        .focus_handle(self.saved_button_focus.clone())
        .on_click(cx.listener(|this, _event, window, cx| this.toggle_saved(window, cx)));
        let popover = open.then(|| {
            let body = div()
                .id("websocket-saved-popover")
                .debug_selector(|| SAVED_POPOVER_SELECTOR.to_owned())
                .w(px_to_rems(SAVED_POPOVER_WIDTH_PX))
                .font_ui(cx)
                .elevation_2(cx)
                .occlude()
                .rounded_sm()
                .mt(DynamicSpacing::Base02.rems(cx))
                .p(DynamicSpacing::Base06.rems(cx))
                .on_mouse_down_out(cx.listener(|this, _event, window, cx| {
                    if this.saved_open {
                        this.close_saved(window, cx);
                    }
                }))
                .child(self.saved_messages.clone())
                .into_any_element();
            hang_at_end(body, FOOTER_TRIGGER_HEIGHT_PX, cx)
        });
        h_flex()
            .items_center()
            .min_w_0()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(div().flex_1().min_w_0().child(self.tab_bar.clone()))
            .child(div().flex_none().relative().child(saved).children(popover))
            .into_any_element()
    }

    /// The Message tab: the composer toolbar, then the editor filling the pane (the
    /// HTTP Body tab's order, Figma 106:2510).
    fn render_message_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .min_h_0()
            .gap(DynamicSpacing::Base06.rems(cx))
            .pt(DynamicSpacing::Base06.rems(cx))
            .child(self.render_composer_footer(window, cx))
            .child(
                div()
                    .id("websocket-composer")
                    .debug_selector(|| COMPOSER_EDITOR_SELECTOR.to_owned())
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().colors().border)
                    .rounded_sm()
                    .bg(cx.theme().colors().editor_background)
                    .child(self.composer_input.clone()),
            )
            .into_any_element()
    }

    /// Format, Beautify (JSON only), then Save, the Send keycap and Send.
    fn render_composer_footer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let connected = matches!(self.state, ConnectionState::Connected { .. });
        let format = Button::new(
            "websocket-format",
            SharedString::new_static(self.composer_kind.label()),
        )
        .style(ButtonStyle::Outlined)
        .size(ButtonSize::Medium)
        .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
        .aria_expanded(self.format_menu.is_some())
        .tooltip(Tooltip::text("Send the message as").hidden(self.format_menu.is_some()))
        .focus_handle(self.format_focus.clone())
        .on_click(cx.listener(|this, _event, window, cx| this.open_format_menu(window, cx)));
        let naming = self.naming_open.then(|| {
            hang_at_end(
                self.render_save_name_popover(window, cx),
                FOOTER_TRIGGER_HEIGHT_PX,
                cx,
            )
        });
        h_flex()
            .id("websocket-composer-toolbar")
            .debug_selector(|| COMPOSER_TOOLBAR_SELECTOR.to_owned())
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .min_w_0()
            .child(div().relative().child(format).children(floating_menu(
                &self.format_menu,
                px_to_rems(FOOTER_TRIGGER_HEIGHT_PX),
                cx,
            )))
            .when(self.composer_kind == ComposerKind::Json, |row| {
                row.child(
                    Button::new("websocket-beautify", "Beautify")
                        .style(ButtonStyle::Outlined)
                        .size(ButtonSize::Medium)
                        .start_icon(Icon::new(IconName::Braces).size(IconSize::Small))
                        .tooltip(Tooltip::text("Format the JSON message"))
                        .on_click(cx.listener(|this, _event, _window, cx| this.beautify(cx))),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .relative()
                    .child(
                        Button::new("websocket-save-message", "Save")
                            .style(ButtonStyle::Outlined)
                            .size(ButtonSize::Medium)
                            .start_icon(Icon::new(IconName::Save).size(IconSize::Small))
                            .aria_expanded(self.naming_open)
                            .tooltip(
                                Tooltip::text("Save the composed message by name")
                                    .hidden(self.naming_open),
                            )
                            .focus_handle(self.save_button_focus.clone())
                            .on_click(cx.listener(|this, _event, window, cx| {
                                if this.naming_open {
                                    this.cancel_naming(window, cx);
                                } else {
                                    this.open_naming(window, cx);
                                }
                            })),
                    )
                    .children(naming),
            )
            // From the keymap, not the focus path: the hint stays while focus is in the
            // URL bar or nowhere (Figma shows it in every state).
            .child(KeyBinding::from_keymap(&request::Send))
            .child(
                Button::new("websocket-send", SharedString::new_static("Send"))
                    .style(ButtonStyle::Filled)
                    .size(ButtonSize::Medium)
                    .start_icon(Icon::new(IconName::Send))
                    .disabled(!connected)
                    .tooltip(Tooltip::for_action(
                        "Send the message on the open session",
                        &request::Send,
                    ))
                    .on_click(cx.listener(|this, _event, _window, cx| this.send_message(cx))),
            )
            .into_any_element()
    }

    fn render_save_name_popover(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let saved = self.saved_messages.read(cx);
        let input = saved.name_input().clone();
        let error = saved
            .error()
            .map(|error| SharedString::from(error.to_string()));
        v_flex()
            .id("websocket-save-name-popover")
            .debug_selector(|| SAVE_NAME_POPOVER_SELECTOR.to_owned())
            .role(Role::Dialog)
            .aria_label(SharedString::new_static("Save message"))
            .w(px_to_rems(SAVE_NAME_POPOVER_WIDTH_PX))
            .font_ui(cx)
            .elevation_2(cx)
            .occlude()
            .rounded_sm()
            .mt(px_to_rems(POPOVER_GAP_PX))
            .p(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.cancel_naming(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _event, window, cx| {
                if this.naming_open {
                    this.cancel_naming(window, cx);
                }
            }))
            .child(
                Label::new(SharedString::new_static("Save message"))
                    .weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(framed_input(&input, window, cx))
            .child(
                Label::new(SharedString::new_static("Saves the body and its format"))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .children(
                error.map(|error| Label::new(error).size(LabelSize::Small).color(Color::Error)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .child(
                        Button::new("websocket-save-name-cancel", "Cancel")
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.cancel_naming(window, cx)
                            })),
                    )
                    .child(
                        Button::new("websocket-save-name-confirm", "Save")
                            .style(ButtonStyle::Filled)
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.saved_messages
                                    .update(cx, |list, cx| list.request_save(cx))
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_subprotocols_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap(DynamicSpacing::Base04.rems(cx))
            .pt(DynamicSpacing::Base06.rems(cx))
            .child(
                Label::new(SharedString::new_static(
                    "Offered in Sec-WebSocket-Protocol, in order, comma-separated",
                ))
                .size(LabelSize::Small)
                .color(Color::Muted),
            )
            .child(framed_input(&self.subprotocols_input, window, cx))
            .into_any_element()
    }

    /// The Settings tab, grouped: Connection, Closing, Message log.
    fn render_settings_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let field = |input: &Entity<TextInput>| {
            framed_input(input, window, cx)
                .flex_none()
                .w(px_to_rems(CONTROL_COLUMN_WIDTH_PX))
                // The numeric rows' unit slot, so every box's right edge lines up.
                .mr(px_to_rems(UNIT_WIDTH_PX))
                .into_any_element()
        };
        let editor = cx.entity().downgrade();
        v_flex()
            .id("websocket-settings")
            .size_full()
            .min_w_0()
            .overflow_y_scroll()
            .pt(DynamicSpacing::Base04.rems(cx))
            .when(self.state.is_live(), |tab| {
                tab.child(
                    Label::new(SharedString::new_static(
                        "Changes apply on the next connect.",
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
            })
            .child(setting_group("Connection", cx))
            .child(self.settings_tab.clone())
            .child(
                setting_group("Closing", cx)
                    .debug_selector(|| SETTINGS_CLOSING_SELECTOR.to_owned()),
            )
            .child(setting_row(
                SharedString::new_static("Default close code"),
                SharedString::new_static(
                    "The code Disconnect starts with: 1000 is a normal closure",
                ),
                field(&self.default_close_code_input),
                cx,
            ))
            .child(setting_row(
                SharedString::new_static("Default close reason"),
                SharedString::new_static("The reason Disconnect starts with, up to 123 bytes"),
                field(&self.default_close_reason_input),
                cx,
            ))
            .child(setting_group("Message log", cx))
            .child(setting_row(
                SharedString::new_static("Show ping/pong"),
                SharedString::new_static("Log ping and pong frames; hidden ones are only counted"),
                Toggle::new(
                    "websocket-show-control",
                    "Show ping/pong",
                    ToggleState::from(self.show_control),
                )
                .kind(ToggleKind::Switch)
                .label_hidden()
                .on_change(move |state, _window, cx| {
                    if editor
                        .update(cx, |editor, cx| {
                            editor.set_show_control_frames(state.is_selected(), cx)
                        })
                        .is_err()
                    {
                        // The tab closed under the click.
                    }
                })
                .into_any_element(),
                cx,
            ))
            .into_any_element()
    }

    fn status_text(&self) -> String {
        let mut text = self.state.text();
        if self.hidden_control > 0 {
            text.push_str(&self.hidden_control_note());
        }
        text
    }

    fn hidden_control_note(&self) -> String {
        let noun = if self.hidden_control == 1 {
            "frame"
        } else {
            "frames"
        };
        format!(" · {} ping/pong {noun} hidden", self.hidden_control)
    }

    /// The chip's words: "Connected · mm:ss" while connected, the state otherwise.
    fn chip_text(&self) -> String {
        match (&self.state, &self.connected_at) {
            (ConnectionState::Connected { protocol }, Some((since, _))) => {
                let elapsed = since.elapsed().as_secs();
                let clock = format!("{:02}:{:02}", elapsed / 60, elapsed % 60);
                match protocol {
                    Some(protocol) => format!("Connected ({protocol}) · {clock}"),
                    None => format!("Connected · {clock}"),
                }
            }
            (state, _) => state.text(),
        }
    }

    /// "since HH:MM:SS · N messages · size", or the hint before any session.
    fn summary_text(&self) -> String {
        let mut text = match &self.connected_at {
            Some((_, clock)) => {
                let noun = if self.message_count == 1 {
                    "message"
                } else {
                    "messages"
                };
                format!(
                    "since {clock} · {} {noun} · {}",
                    self.message_count,
                    ui::format::format_size(self.message_bytes)
                )
            }
            None if self.state == ConnectionState::Idle => "Connect to start a session".to_string(),
            None => String::new(),
        };
        if self.hidden_control > 0 {
            text.push_str(&self.hidden_control_note());
        }
        text
    }

    /// "Messages", the connection chip and the summary: the HTTP status line's place.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.status_text();
        let status = cx.theme().status();
        let colors = cx.theme().colors();
        let connected = matches!(self.state, ConnectionState::Connected { .. });
        let (background, border, foreground) = if connected {
            (
                status.success_background,
                status.success_border,
                status.success,
            )
        } else {
            (colors.element_background, colors.border, colors.text_muted)
        };
        let text_selector = format!("{WEBSOCKET_STATUS_SELECTOR}-{text}");
        let label = SharedString::from(text);
        let chip = h_flex()
            .flex_none()
            .h(px_to_rems(CHIP_HEIGHT_PX))
            .px(DynamicSpacing::Base06.rems(cx))
            .gap(DynamicSpacing::Base04.rems(cx))
            .items_center()
            .rounded(px_to_rems(CHIP_HEIGHT_PX / 2.))
            .border_1()
            .border_color(border)
            .bg(background)
            .when(self.state == ConnectionState::Connecting, |chip| {
                chip.child(
                    Icon::new(IconName::LoaderCircle)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .child(
                div()
                    .flex_none()
                    .size(px_to_rems(CHIP_DOT_PX))
                    .rounded_full()
                    .bg(foreground),
            )
            .child(
                div()
                    .text_ui_size(TextSize::Small, cx)
                    .text_color(foreground)
                    .child(SharedString::from(self.chip_text())),
            );
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .py(DynamicSpacing::Base04.rems(cx))
            // The HTTP "Response" title's style (status_line.rs).
            .child(
                Headline::new(SharedString::new_static("Messages"))
                    .size(HeadlineSize::Small)
                    .color(Color::Default),
            )
            .child(
                h_flex()
                    .id("websocket-status")
                    .debug_selector(|| WEBSOCKET_STATUS_SELECTOR.to_owned())
                    .role(Role::Status)
                    .aria_label(label)
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .child(chip)
                    .child(
                        div().min_w_0().debug_selector(move || text_selector).child(
                            Label::new(SharedString::from(self.summary_text()))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    ),
            )
            .into_any_element()
    }
}

/// A single-line input in its one frame: `ui::field_box` (28 px, text inset 8 px,
/// `border_focused` while focused); the input draws no box or ring of its own.
fn framed_input(input: &Entity<TextInput>, window: &Window, cx: &App) -> gpui::Div {
    let focus = input.read(cx).focus_handle(cx);
    ui::components::form_field::field_box(&focus, window, cx)
        .h(px_to_rems(FIELD_HEIGHT_PX))
        .bg(cx.theme().colors().editor_background)
        .child(div().flex_1().min_w_0().child(input.clone()))
}

/// A popover row's leading label ("Code", "Reason").
fn popover_row_label(text: &'static str) -> AnyElement {
    div()
        .flex_none()
        .w(px_to_rems(POPOVER_LABEL_WIDTH_PX))
        .child(
            Label::new(SharedString::new_static(text))
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

/// A popover hung under a trigger's trailing edge (the trigger's wrapper is
/// `.relative()`), in a floating layer snapped to the window.
fn hang_at_end(popover: AnyElement, trigger_height_px: f32, cx: &App) -> AnyElement {
    div()
        .absolute()
        .top(px_to_rems(trigger_height_px))
        .right_0()
        .child(
            gpui::deferred(
                gpui::anchored()
                    .anchor(gpui::Anchor::TopRight)
                    .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                    .child(popover),
            )
            .with_priority(1),
        )
        .into_any_element()
}

/// What a close code means, beside the Disconnect popover's code field.
fn close_code_meaning(code: &str) -> &'static str {
    match code.parse::<u16>() {
        Ok(1000) => "Normal closure",
        Ok(1001) => "Going away",
        Ok(1002) => "Protocol error",
        Ok(1003) => "Unsupported data",
        Ok(1007) => "Invalid payload data",
        Ok(1008) => "Policy violation",
        Ok(1009) => "Message too big",
        Ok(1010) => "Mandatory extension",
        Ok(1011) => "Internal error",
        Ok(1012) => "Service restart",
        Ok(1013) => "Try again later",
        Ok(1014) => "Bad gateway",
        Ok(3000..=3999) => "Registered by a library or framework",
        Ok(4000..=4999) => "Private use",
        _ => "Use 1000-1003, 1007-1014 or 3000-4999",
    }
}

/// Why Connect refuses the auth kinds a session cannot carry (`websocket_client`'s
/// wording).
fn unsupported_auth_error() -> InlineError {
    InlineError {
        message: "WebSocket connections support Basic, Bearer and API key auth.".to_string(),
        fix: "Choose one of those, or No Auth.".to_string(),
    }
}

/// What a session needs from the editor, taken when Connect is pressed.
struct SessionInput {
    shape: HttpRequest,
    ancestors: Vec<Auth>,
    scopes: Arc<ScopeStack>,
    sources: SecretSources,
    installation_key: Option<String>,
    /// The active environment's name, for the unset-variable message.
    environment: Option<String>,
    subprotocols: Vec<String>,
    websocket_settings: WebSocketSettings,
    name: String,
    id: ItemId,
}

/// The connection settings `draft` saves: what a connect enforces.
pub(crate) fn websocket_settings_of(draft: &WebSocketRequest) -> WebSocketSettings {
    WebSocketSettings::from_request_settings(draft.settings.as_ref())
}

/// The request ready for `websocket_client::connect`: variables, secrets and auth
/// resolved.
struct Opened {
    request: WebSocketRequest,
    settings: SendSettings,
    secrets: SecretValues,
}

/// Resolve the session's request off the foreground: `prepare` reads the keychain.
fn resolve_session(input: &SessionInput) -> Result<Opened, (InlineError, Option<PipelineError>)> {
    let ancestors: Vec<&Auth> = input.ancestors.iter().collect();
    let mut dynamics = DynamicValues::new();
    let prepared = prepare(
        &input.shape,
        &ancestors,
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
    match prepared.auth {
        AppliedAuth::None | AppliedAuth::Applied => {}
        AppliedAuth::Unsupported { .. } => return Err((unsupported_auth_error(), None)),
        AppliedAuth::Incomplete { kind, missing } => {
            return Err((
                InlineError {
                    message: format!("{kind} auth needs a {missing}."),
                    fix: "Fill it in or choose No Auth.".to_string(),
                },
                None,
            ));
        }
    }
    let mut subprotocols = Vec::new();
    for template in &input.subprotocols {
        let resolved = variables::resolve(template, &input.scopes, &mut dynamics)
            .map_err(|error| (resolve_inline_error(&error.to_string()), None))?;
        subprotocols.push(resolved.text);
    }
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
        request: WebSocketRequest {
            id: input.id,
            name: input.name.clone(),
            url: resolved.url.to_string(),
            headers,
            // Already on the resolved URL.
            params: Vec::new(),
            subprotocols,
            // Already applied by `prepare`.
            auth: Auth::None,
            settings: None,
            saved_messages: Vec::new(),
            extra: BTreeMap::new(),
        },
        settings: resolved.settings,
        secrets: prepared.secrets_used,
    })
}

pub(crate) fn resolve_inline_error(message: &str) -> InlineError {
    InlineError {
        message: message.to_string(),
        fix: "Check the variables this request references.".to_string(),
    }
}

/// When an invalid URL is down to `{{names}}` nothing resolves, say which ones and
/// where they are missing, as the HTTP tabs name unresolved variables: "{{nope}} is not
/// set in Development" reads better than the half-resolved URL. Names only — never a
/// value.
pub(crate) fn unset_variable_error(
    error: &PipelineError,
    url_template: &str,
    scopes: &ScopeStack,
    environment: Option<&str>,
) -> Option<InlineError> {
    if !matches!(
        error,
        PipelineError::Transport(http_engine::TransportError::InvalidUrl { .. })
    ) {
        return None;
    }
    let resolved = variables::resolve(url_template, scopes, &mut DynamicValues::new()).ok()?;
    let names: Vec<String> = resolved
        .unresolved
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect();
    let (listed, verb) = match names.as_slice() {
        [] => return None,
        [name] => (name.clone(), "is"),
        [rest @ .., last] => (format!("{} and {last}", rest.join(", ")), "are"),
    };
    let message = match environment {
        Some(environment) => format!("{listed} {verb} not set in {environment}."),
        None => format!("{listed} {verb} not set."),
    };
    Some(InlineError {
        message,
        fix: "Set a value in the active environment, or correct the URL.".to_string(),
    })
}

pub(crate) fn pipeline_inline_error(error: &PipelineError) -> InlineError {
    match error {
        PipelineError::Transport(error) => InlineError {
            message: error.user_message(),
            fix: error.suggested_fix().to_string(),
        },
        PipelineError::Resolve(error) => resolve_inline_error(&error.to_string()),
        PipelineError::OAuthTokenMissing { reason } => InlineError {
            message: reason.user_message(),
            fix: reason.suggested_fix().to_string(),
        },
    }
}

/// One step of the session loop: a command from the editor or an event of the socket.
enum Step {
    Command(Option<Command>),
    Event(Option<FrameEvent>),
}

/// Resolve, connect and pump the session until it ends or the editor drops this task.
async fn run_session(
    this: WeakEntity<WebSocketEditor>,
    input: SessionInput,
    mut commands: mpsc::UnboundedReceiver<Command>,
    cx: &mut gpui::AsyncWindowContext,
) {
    let resolved = cx
        .background_spawn(async move {
            let result = resolve_session(&input);
            (input, result)
        })
        .await;
    let (input, opened) = resolved;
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
        crate::session_history::websocket_history_shape(&input.shape, &input.subprotocols),
        secrets.clone(),
    )
    .recorded_in(input.installation_key.clone());
    let (handle, stream) =
        match connect_with_settings(&opened.request, &[], network, input.websocket_settings) {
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
            let (store, log) = WebSocketEditor::new_log(secrets.clone(), window, cx);
            editor.store = store;
            editor.log = log;
            editor.sync_control_switch(cx);
            cx.notify();
        })
    });
    if !matches!(fresh, Ok(Ok(()))) {
        return;
    }
    let mut session = FrameSession::from_settings_session(handle, stream);
    loop {
        let step = {
            let command = commands.next().fuse();
            let event = session.next().fuse();
            futures::pin_mut!(command, event);
            match futures::future::select(command, event).await {
                Either::Left((command, _)) => Step::Command(command),
                Either::Right((event, _)) => Step::Event(event),
            }
        };
        match step {
            Step::Command(Some(Command::Send(message))) => session.send(message),
            Step::Command(Some(Command::Close { code, reason })) => {
                if let Err(error) = session.close(code, reason) {
                    update(&this, cx, move |editor, cx| {
                        editor.show_compose_error(&error, cx)
                    });
                }
            }
            // The editor is gone: dropping the session closes the socket, from this side.
            Step::Command(None) => {
                recorder.record(&SessionEvent::Closed {
                    reason: CloseReason::Client,
                });
                finish_recording(recorder, cx);
                return;
            }
            Step::Event(None) => {
                update(&this, cx, |editor, cx| {
                    if editor.state.is_live() {
                        editor.set_state(
                            ConnectionState::Closed {
                                initiator: CloseInitiator::Lost,
                                code: None,
                                reason: String::new(),
                            },
                            cx,
                        );
                    }
                    editor.commands = None;
                    cx.notify();
                });
                finish_recording(recorder, cx);
                return;
            }
            Step::Event(Some(event)) => {
                let (session_event, control, state_change) = session_event_of(event);
                let ended = matches!(state_change, Some(ConnectionState::Closed { .. }));
                recorder.record(&session_event);
                update(&this, cx, |_editor, cx| recorder.publish(cx));
                let counted = match &session_event {
                    SessionEvent::Sent(message) | SessionEvent::Received(message) => {
                        Some(message.size)
                    }
                    _ => None,
                };
                let shown = !control
                    || this
                        .read_with(cx, |editor, _| editor.show_control)
                        .unwrap_or(false);
                let inline = match &session_event {
                    SessionEvent::Error(error) => {
                        Some(InlineError::session_preview(&error.message))
                    }
                    _ => None,
                };
                if shown {
                    let prepared = Tokio::spawn(cx, {
                        let secrets = secrets.clone();
                        async move { SessionStore::prepare(session_event, &secrets).await }
                    });
                    match prepared.await {
                        Ok(Ok(prepared)) => {
                            update(&this, cx, move |editor, cx| editor.on_frame(prepared, cx))
                        }
                        Ok(Err(error)) => {
                            let message =
                                format!("A message could not be kept in the log: {error}");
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
                    if !shown {
                        editor.hidden_control += 1;
                    } else if let Some(size) = counted {
                        editor.message_count += 1;
                        editor.message_bytes = editor.message_bytes.saturating_add(size);
                    }
                    if let Some(state) = state_change {
                        editor.set_state(state, cx);
                    }
                    if let Some(inline) = inline {
                        editor.inline_error = Some(inline);
                    }
                    if ended {
                        editor.commands = None;
                    }
                    cx.notify();
                });
                if ended {
                    finish_recording(recorder, cx);
                    return;
                }
            }
        }
    }
}

/// Leave the session's one Console entry and one History row — even when its tab
/// already closed: the row was written on connect and must not stay `open`.
fn finish_recording(recorder: SessionRecording, cx: &mut AsyncApp) {
    cx.update(move |cx| recorder.finish(cx));
}

/// Run `change` on the editor if the tab is still open.
fn update(
    this: &WeakEntity<WebSocketEditor>,
    cx: &mut AsyncApp,
    change: impl FnOnce(&mut WebSocketEditor, &mut Context<WebSocketEditor>),
) {
    if this.update(cx, change).is_err() {
        // The tab closed; its session goes with it.
    }
}

/// The shared session event a frame event stands for, whether it is a ping or pong, and
/// the connection state it moves the editor to.
fn session_event_of(event: FrameEvent) -> (SessionEvent, bool, Option<ConnectionState>) {
    match event {
        FrameEvent::Connecting { target } => (
            SessionEvent::Connecting { target },
            false,
            Some(ConnectionState::Connecting),
        ),
        FrameEvent::Connected { details } => {
            let state = ConnectionState::Connected {
                protocol: details.protocol.clone(),
            };
            (SessionEvent::Connected { details }, false, Some(state))
        }
        FrameEvent::Sent(message) => (SessionEvent::Sent(message), false, None),
        FrameEvent::Received { message, control } => {
            (SessionEvent::Received(message), control, None)
        }
        FrameEvent::Error(error) => (SessionEvent::Error(error), false, None),
        FrameEvent::Closed {
            initiator,
            code,
            reason,
        } => {
            let close = match initiator {
                CloseInitiator::Client => CloseReason::Client,
                CloseInitiator::Server => CloseReason::Server {
                    code,
                    reason: reason.clone(),
                },
                CloseInitiator::Lost => CloseReason::Lost,
                CloseInitiator::Refused => CloseReason::Refused {
                    status: code.unwrap_or_default(),
                },
            };
            let state = ConnectionState::Closed {
                initiator,
                code,
                reason,
            };
            (SessionEvent::Closed { reason: close }, false, Some(state))
        }
    }
}

impl SavesToFile for WebSocketEditor {
    fn draft_request(&self) -> Request {
        Request::WebSocket(self.draft.clone())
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

    /// No up-front refusal, like the GraphQL tab: every save asks the disk.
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
        let Request::WebSocket(written) = written else {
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

impl Focusable for WebSocketEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl workspace::Item for WebSocketEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        self.draft.name.clone().into()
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
            badge: SharedString::new_static(RequestKind::WebSocket.label()),
            url: self.draft.url.clone().into(),
        })
    }
}

impl Render for WebSocketEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab: AnyElement = match self.active_tab {
            PARAMS_TAB_INDEX => self.params.clone().into_any_element(),
            AUTH_TAB_INDEX => self.auth_tab.clone().into_any_element(),
            HEADERS_TAB_INDEX => self.headers.clone().into_any_element(),
            SUBPROTOCOLS_TAB_INDEX => self.render_subprotocols_tab(window, cx),
            SETTINGS_TAB_INDEX => self.render_settings_tab(window, cx),
            _ => self.render_message_tab(window, cx),
        };
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .key_context(REQUEST_EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::handle_focus_url_bar))
            // Ctrl/Cmd-Enter sends the composed message (the HTTP tab's Send key).
            .on_action(cx.listener(|this, _: &request::Send, _window, cx| this.send_message(cx)))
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
                    .child(self.render_url_row(window, cx))
                    .children(self.render_inline_error(cx))
                    .children(render_notice(
                        self.binding.workspace_connect(),
                        cx.listener(|editor, _event, window, cx| {
                            editor.connect_workspace(window, cx)
                        }),
                    ))
                    .child(self.render_tab_strip(window, cx))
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

/// A fresh WebSocket draft, as `NewWebSocketRequest` opens it.
pub(crate) fn fresh_websocket_request() -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from(NEW_REQUEST_NAME),
        url: String::new(),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Register `NewWebSocketRequest` and the WebSocket opener (tree and quick open).
pub fn init(cx: &mut App) {
    cx.on_action(open_new_websocket_request);
    register_opener(RequestKind::WebSocket, open_websocket, cx);
}

/// `NewWebSocketRequest`: a fresh WebSocket tab with the cursor in its URL field.
fn open_new_websocket_request(_: &NewWebSocketRequest, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |_root, window, cx| {
                if let Err(error) =
                    open_websocket(Request::WebSocket(fresh_websocket_request()), window, cx)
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

/// WebSocket's opener: the request's tab in the center pane, or the one already showing
/// it.
fn open_websocket(
    request: Request,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), OpenItemError> {
    let Request::WebSocket(websocket) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let pane = workspace.read(cx).center_pane().clone();
    let open = pane.update(cx, |pane, cx| {
        pane.activate_item_with_persistent_id(&websocket.id.to_string(), cx)
    });
    if let Some(editor) = open.and_then(|view| view.downcast::<WebSocketEditor>().ok()) {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
        return Ok(());
    }
    let editor = cx.new(|cx| WebSocketEditor::new(websocket, window, cx));
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    Ok(())
}

/// The one key a WebSocket tab's saved draft is wrapped under (`session_binding`).
const DRAFT_KEY: &str = "websocket_draft";

/// The item kind `workspace::Restore` rebuilds a saved WebSocket tab through: the
/// draft [`workspace::Item::serialize_draft`] stored, under the id it was saved under,
/// with the binding it was saved with. Restored idle: no socket opens on relaunch.
pub fn restore_item_kind() -> workspace::ItemFactory {
    Arc::new(
        |item_id: &str, draft: Option<String>, window: &mut Window, cx: &mut App| {
            let (request, binding) =
                session_binding::draft_of::<WebSocketRequest>(draft.as_deref()?, DRAFT_KEY)?;
            if request.id.to_string() != item_id {
                return None;
            }
            // Set while the editor is built, so the scope wire's `observe_new` sees it.
            let editor = cx.new(|cx| WebSocketEditor {
                binding,
                ..WebSocketEditor::new(request, window, cx)
            });
            Some(Box::new(editor))
        },
    )
}

#[path = "websocket_settings_tab.rs"]
pub mod websocket_settings_tab;

#[cfg(test)]
#[path = "websocket_editor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "websocket_layout_tests.rs"]
mod layout_tests;

#[cfg(test)]
#[path = "websocket_console_tests.rs"]
mod console_tests;

impl VariableLineHost for WebSocketEditor {
    fn line(&self) -> &VariableLine {
        &self.variable_line
    }

    fn line_mut(&mut self) -> &mut VariableLine {
        &mut self.variable_line
    }

    fn line_inputs(&self) -> LineInputs<'_> {
        LineInputs {
            request: Cow::Owned(http_shape(&self.draft)),
            extra: self.draft.subprotocols.iter().map(String::as_str).collect(),
            scopes: &self.scopes,
            sources: &self.secret_sources,
            connect: self.binding.workspace_connect(),
        }
    }
}

#[cfg(test)]
#[path = "session_edge_tests.rs"]
mod edge_tests;

#[cfg(test)]
#[path = "websocket_polish_tests.rs"]
mod polish_tests;
