//! The gRPC request tab (PRD REQ-GRPC-01..05): a [`GrpcEditor`] item holding a
//! [`GrpcRequest`] draft.
//!
//! - The URL row is board 25:2688's: a fixed "gRPC" cell with the target, the method
//!   picker and Invoke. Under it the Schema row picks where the service definitions come
//!   from — server reflection, `.proto` files or a descriptor set — and counts the
//!   services found. The tabs are Message, Metadata, Auth and Settings (TLS, deadline).
//! - Descriptors load on a background task whenever the target, TLS or the source
//!   changes; a newer load replaces (and so cancels) the one in flight. A failure shows
//!   its exact message under the Schema row, with "Import .proto files" for a server
//!   without reflection: it copies the chosen files into the workspace's `protos/`
//!   folder and loads them from there (`proto_import.rs`).
//! - The method picker is board 103:1715's: a search field, the methods grouped by
//!   service with a kind badge each (stream kinds in the success colour), input → output
//!   types, and a footer with the keys and counts. ↑/↓ move, Enter picks, Esc closes.
//! - The Message tab edits proto3 JSON; "Use example message" fills it from the input
//!   descriptor, and every edit is validated against the input type, naming the field
//!   path that is wrong.
//! - Invoke runs `grpc_client::unary::call_unary` on the tokio runtime in a stored
//!   [`Task`]; Cancel drops it. The status and reply land in the shared [`ResponseView`]
//!   (`set_grpc_response`). Each call is one session for the recorder
//!   ([`SessionRecording`]): one Console entry and one History row with protocol `grpc`.
//! - A streaming method's Invoke opens a session in the Message log instead
//!   (`grpc_streaming.rs`).
//! - The Message tab's "Definition" toggle opens a side panel with the method's input
//!   and output message fields (`grpc_definition.rs`).
//! - `workspace::Save` writes a `.grpc.json` item through the shared save path.
//!
//! Descriptor loading lives in `grpc_descriptors.rs`, the method picker in
//! `grpc_method_picker.rs`.
//!
//! `Decision:` the TLS switch and the deadline live on the Settings tab; board 25:2688
//! draws only the tab, and a `grpcs://`/`https://` target turns TLS on by itself.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use api_model::{
    Auth, Body, CloseReason, ConnectionDetails, DescriptorSource, GrpcRequest, HttpRequest, ItemId,
    KeyValue, Message, Method, Payload, ProtocolFields, RawLanguage, Request, SecretValues,
    SessionError, SessionEvent, SessionMessageKind,
};
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Role, SharedString, Subscription, Task, WeakEntity, Window,
};
use gpui_tokio::Tokio;
use grpc_client::descriptors::{MethodInfo, MethodKind};
use grpc_client::grpc_web::{self, GrpcWebError};
use grpc_client::message_json::{self, MessageError};
use grpc_client::unary::{GrpcError, GrpcResponse, call_unary};
use http_engine::{TransportError, prepare};
use prost_reflect::{DescriptorPool, MessageDescriptor};
use pustman_actions::request::{Cancel, FocusUrlBar, Send};
use pustman_actions::workspace::{NewGrpcRequest, Save};
use response_viewer::ResponseView;
use serde_json::Value;
use text_input::{TextArea, TextInput, TextInputEvent};
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack};
use workspace::Workspace;

use crate::auth_tab::{AuthTab, AuthTabEvent};
use crate::grpc_transport::{GrpcTransport, REFLECTION_OVER_WEB_FIX, web_refusal};
use crate::key_value_table::{KeyValueTable, KeyValueTableEvent, KeyValueTableShape};
use crate::open_item::{OpenItemError, RequestKind, register_opener};
use crate::save::{SavesToFile, file_in, save_tab, window_root};
use crate::send::InlineError;
use crate::session_binding::{self, SessionBinding};
use crate::session_recording::SessionRecording;
use crate::websocket_editor::pipeline_inline_error;
use crate::workspace_connect::{KeptUnbound, WorkspaceConnect, render_notice};
use crate::{HistoryOrigin, OpenedFromHistory, REQUEST_EDITOR_CONTEXT, SecretSources};

#[path = "grpc_definition.rs"]
pub mod grpc_definition;
// A sibling of `grpc_definition` so the `grpc_definition::` test filter keeps its count.
#[cfg(test)]
#[path = "grpc_definition_keys_tests.rs"]
mod grpc_definition_keys_tests;
#[path = "grpc_descriptors.rs"]
mod grpc_descriptors;
#[path = "grpc_method_picker.rs"]
mod grpc_method_picker;
#[path = "grpc_streaming.rs"]
pub mod grpc_streaming;
#[path = "proto_import.rs"]
pub mod proto_import;

pub use grpc_descriptors::Descriptors;
use grpc_descriptors::{
    DESCRIPTOR_SET_SOURCE_INDEX, PROTO_SOURCE_INDEX, REFLECTION_SOURCE_INDEX, RELOAD_DELAY,
    input_descriptor, source_index, source_path_text,
};
pub use grpc_method_picker::kind_label;
use grpc_method_picker::{MethodPicker, short_name};

/// The protocol label History and the Console share for gRPC calls.
pub const PROTOCOL: &str = "grpc";

/// The selector the schema row's proto-path field box paints under.
pub const GRPC_SOURCE_PATH_FIELD_SELECTOR: &str = "grpc-source-path-field";
/// The selector the Settings tab's deadline field box paints under.
pub const GRPC_DEADLINE_FIELD_SELECTOR: &str = "grpc-deadline-field";
/// The debug selector of the call's error under the URL row.
pub const GRPC_INLINE_ERROR_SELECTOR: &str = "grpc-inline-error";
/// The debug selector of the message's validation error.
pub const GRPC_MESSAGE_ERROR_SELECTOR: &str = "grpc-message-error";
/// The debug selector of the descriptor load's error under the Schema row.
pub const GRPC_DESCRIPTOR_ERROR_SELECTOR: &str = "grpc-descriptor-error";
/// The id and debug selector of the Schema row's Cancel button while a load runs.
pub const GRPC_DESCRIPTOR_CANCEL_SELECTOR: &str = "grpc-descriptor-cancel";
/// The debug selector of the open method picker.
pub const GRPC_METHOD_PICKER_SELECTOR: &str = "grpc-method-picker";
/// The debug selector of the Message tab's "Use example message" control.
pub const GRPC_USE_EXAMPLE_SELECTOR: &str = "grpc-use-example";
/// The debug selector of the Invoke button.
pub const GRPC_INVOKE_SELECTOR: &str = "grpc-invoke";

/// Test hook: the empty message editor's hint.
pub const GRPC_MESSAGE_HINT_SELECTOR: &str = "grpc-message-hint";

/// Test hook: the "Plaintext" flag beside Invoke while the call goes without TLS.
pub const GRPC_PLAINTEXT_FLAG_SELECTOR: &str = "grpc-plaintext-flag";

/// Whether `request` goes out without TLS: an `http://`/`grpc://` target, or a bare
/// `host:port` with TLS off.
pub fn is_plaintext(request: &GrpcRequest) -> bool {
    match request.target.trim().split_once("://") {
        Some((scheme, _)) => matches!(scheme, "http" | "grpc"),
        None => !request.tls,
    }
}
/// The debug selector of the method picker's trigger.
pub const GRPC_METHOD_TRIGGER_SELECTOR: &str = "grpc-method-trigger";

/// The name a new gRPC tab is born with.
const NEW_REQUEST_NAME: &str = "Untitled gRPC Request";

/// The request tab strip, in order.
const MESSAGE_TAB_INDEX: usize = 0;
const METADATA_TAB_INDEX: usize = 1;
const AUTH_TAB_INDEX: usize = 2;
const SETTINGS_TAB_INDEX: usize = 3;

const CONTROL_HEIGHT_PX: f32 = 32.;

const MESSAGE_HINT: &str = "The request message as JSON, e.g. { \"name\": \"world\" }";
/// One open gRPC request.
pub struct GrpcEditor {
    focus_handle: FocusHandle,
    draft: GrpcRequest,
    /// The request as of the last save: the dirty dot compares against it.
    saved: GrpcRequest,
    target_input: Entity<TextInput>,
    /// The `.proto` files (comma separated) or the descriptor set path.
    source_path_input: Entity<TextInput>,
    message_input: Entity<TextArea>,
    deadline_input: Entity<TextInput>,
    metadata: Entity<KeyValueTable>,
    auth_tab: Entity<AuthTab>,
    tab_bar: Entity<TabBar>,
    active_tab: usize,
    source_bar: Entity<TabBar>,
    /// The Settings tab's transport choice.
    transport_bar: Entity<TabBar>,
    descriptors: Descriptors,
    pool: Option<DescriptorPool>,
    /// Every method in [`Self::pool`], sorted by service then method.
    methods: Vec<MethodInfo>,
    /// The load in flight; replacing it cancels the older one.
    pending_load: Option<Task<()>>,
    /// Overrides the reflection timeouts (tests shrink them).
    reflection_timeouts: Option<grpc_client::grpc_channel::Timeouts>,
    picker: Option<MethodPicker>,
    picker_focus: FocusHandle,
    /// The last generated example: a message still equal to it is replaced when another
    /// method is picked; a hand-edited one is kept.
    last_example: Option<String>,
    /// "Use example message" is asking before it replaces a hand-edited message.
    example_confirm_open: bool,
    example_button_focus: FocusHandle,
    example_cancel_focus: FocusHandle,
    message_error: Option<MessageError>,
    deadline_error: Option<SharedString>,
    inline_error: Option<InlineError>,
    /// The call in flight; dropping it cancels the call.
    pending_call: Option<Task<()>>,
    /// The call's Console entry and History row while it runs.
    recording: Option<SessionRecording>,
    last_response: Option<GrpcResponse>,
    response_view: Entity<ResponseView>,
    secret_sources: SecretSources,
    /// What `{{variables}}` resolve against (the scope wire sets it).
    scopes: Arc<ScopeStack>,
    /// The tab's workspace binding, as a session tab's (`session_binding`).
    binding: SessionBinding,
    /// Whether the last failure was a TLS handshake a plaintext server refused: the
    /// error offers "Retry without TLS".
    offers_plaintext: bool,
    /// The folder relative `.proto` paths resolve against: the window's workspace.
    workspace_root: Option<PathBuf>,
    /// Whether the descriptor paths were typed in this tab. Paths read from a workspace
    /// file are untrusted: until the user edits them, they must resolve inside the
    /// workspace (`grpc_descriptors::confine`).
    paths_confirmed: bool,
    save_root: Option<PathBuf>,
    had_file_in: Option<PathBuf>,
    file_gone: bool,
    split_focus: FocusHandle,
    /// The streaming call and its Message log.
    stream: grpc_streaming::GrpcStream,
    /// "Import .proto files" in flight.
    proto_import: proto_import::ProtoImport,
    /// The Message tab's Definition panel.
    definition: grpc_definition::DefinitionPanel,
    _subscriptions: Vec<Subscription>,
}

/// The HTTP-shaped request the Auth tab, History and the Console read: the target as
/// the URL and the metadata as headers.
fn http_shape(request: &GrpcRequest) -> HttpRequest {
    HttpRequest {
        id: request.id,
        name: request.name.clone(),
        method: Method::Post,
        url: request.target.clone(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: request.metadata.clone(),
        body: Body::None,
        auth: request.auth.clone(),
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Milliseconds since the Unix epoch, as [`Message::at`] counts.
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// One JSON message of the call, for the session recorder.
fn json_message(json: &str) -> Message {
    let bytes = json.as_bytes().to_vec();
    Message {
        at: now_millis(),
        kind: SessionMessageKind::Json,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        payload: Payload::Inline(bytes),
        fields: ProtocolFields::Grpc { message_index: 0 },
    }
}

/// What the call's Console entry and History row must mask besides its resolved
/// secrets: the metadata values and the auth credentials (Bearer token, Basic
/// password, API key value).
fn call_secrets_values(request: &GrpcRequest) -> Vec<String> {
    let credential = match &request.auth {
        Auth::Bearer { token, .. } => token.clone(),
        Auth::Basic { password, .. } => password.clone(),
        Auth::ApiKey { value, .. } => value.clone(),
        _ => None,
    };
    request
        .metadata
        .iter()
        .filter(|row| row.enabled)
        .filter_map(|row| row.value.clone())
        .chain(credential)
        .filter(|value| !value.is_empty())
        .collect()
}

/// What to do about a call that never reached a status.
fn suggested_fix(error: &GrpcError) -> String {
    match error {
        GrpcError::InvalidTarget { .. } => {
            String::from("Write the target as host:port, e.g. localhost:50051.")
        }
        GrpcError::UnknownMethod { .. } => {
            String::from("Reload the service definitions and pick the method again.")
        }
        GrpcError::Message(_) => String::from("Fix the field the Message tab points at."),
        GrpcError::Metadata { .. } => String::from("Fix the row on the Metadata tab."),
        GrpcError::UnsupportedAuth => {
            String::from("Choose Bearer, Basic or API key on the Auth tab.")
        }
        GrpcError::Transport(error) => error.suggested_fix().to_string(),
        GrpcError::Connect(_) => String::from(
            "Check the target, the TLS switch on the Settings tab and that the server is running.",
        ),
        // Both messages already say what to check; the fix row points at the retry.
        GrpcError::ConnectTimeout { .. } | GrpcError::NotGrpc(_) => {
            String::from("Fix the target, then invoke again.")
        }
    }
}

/// Whether `error` is a TLS handshake that failed against a bare `host:port` with TLS
/// on — what a plaintext server answers to a TLS client hello. A target with its own
/// scheme chose TLS on purpose, so it is not second-guessed.
pub(crate) fn is_tls_handshake_failure(request: &GrpcRequest, error: &GrpcError) -> bool {
    if !request.tls || request.target.contains("://") {
        return false;
    }
    let text = match error {
        GrpcError::Transport(TransportError::Tls { .. }) => return true,
        GrpcError::Transport(error) => error.user_message(),
        GrpcError::Connect(message) => message.clone(),
        _ => return false,
    };
    text.contains("InvalidContentType")
        || text.contains("corrupt message")
        || text.contains("tls handshake")
}

/// What a TLS handshake that failed against a bare `host:port` says: why, and the way
/// out. Nothing falls back to plaintext on its own.
pub(crate) fn tls_handshake_error(target: &str) -> InlineError {
    InlineError {
        message: format!(
            "TLS is on, but {} did not complete a TLS handshake — the server may only accept plaintext connections.",
            target.trim()
        ),
        fix: String::from(
            "Retry without TLS, or turn TLS off on the Settings tab, if you trust this network.",
        ),
    }
}

/// The header name the target rides through `prepare` under, so its `{{variables}}`
/// and secrets resolve with the metadata's.
const TARGET_CARRIER: &str = "x-pustman-grpc-target";
/// The header-name prefix the auth fields ride under, in field order.
const AUTH_CARRIER: &str = "x-pustman-grpc-auth-";
/// The URL `prepare` sees: the target travels as a header, since a bare `host:port`
/// is no URL.
const CARRIER_URL: &str = "http://grpc.invalid/";

/// One call's request with every `{{variable}}` resolved, and the secret values it
/// carries for redaction.
pub(crate) struct ResolvedCall {
    pub(crate) request: GrpcRequest,
    pub(crate) secrets: SecretValues,
}

/// The auth fields that may hold templates, in the order [`with_auth_fields`] reads.
fn auth_fields(auth: &Auth) -> Vec<String> {
    let field = |value: &Option<String>| value.clone().unwrap_or_default();
    match auth {
        Auth::Bearer { token, .. } => vec![field(token)],
        Auth::Basic {
            username, password, ..
        } => vec![field(username), field(password)],
        Auth::ApiKey { key, value, .. } => vec![field(key), field(value)],
        _ => Vec::new(),
    }
}

/// `auth` with its template fields replaced by `resolved`, in [`auth_fields`] order.
fn with_auth_fields(auth: &Auth, resolved: &[String]) -> Auth {
    let field = |index: usize| resolved.get(index).cloned();
    match auth.clone() {
        Auth::Bearer { extra, .. } => Auth::Bearer {
            token: field(0),
            extra,
        },
        Auth::Basic { extra, .. } => Auth::Basic {
            username: field(0),
            password: field(1),
            extra,
        },
        Auth::ApiKey {
            location, extra, ..
        } => Auth::ApiKey {
            key: field(0),
            value: field(1),
            location,
            extra,
        },
        other => other,
    }
}

fn carrier_row(key: String, value: String) -> KeyValue {
    KeyValue {
        key,
        value: Some(value),
        description: None,
        enabled: true,
        extra: BTreeMap::new(),
    }
}

/// Resolve `request`'s target, metadata, auth and message against `scopes`, reading
/// its secrets from `sources` (`http_engine::prepare`: an unset secret fails the call
/// before anything is dialed). Reads the keychain: call it off the foreground.
pub(crate) fn resolve_grpc(
    request: &GrpcRequest,
    scopes: &ScopeStack,
    sources: &SecretSources,
) -> Result<ResolvedCall, InlineError> {
    let auth = auth_fields(&request.auth);
    let mut headers = vec![carrier_row(
        TARGET_CARRIER.to_string(),
        request.target.clone(),
    )];
    headers.extend(
        auth.iter()
            .enumerate()
            .map(|(index, value)| carrier_row(format!("{AUTH_CARRIER}{index}"), value.clone())),
    );
    headers.extend(request.metadata.iter().filter(|row| row.enabled).cloned());
    let shape = HttpRequest {
        url: CARRIER_URL.to_string(),
        headers,
        body: Body::Raw {
            language: RawLanguage::Json,
            text: request.message.clone(),
            extra: BTreeMap::new(),
        },
        auth: Auth::None,
        ..http_shape(request)
    };
    let mut dynamics = DynamicValues::new();
    let prepared = prepare(
        &shape,
        &[],
        scopes,
        sources.store.as_ref(),
        sources.key_of.as_ref(),
        &mut dynamics,
    )
    .map_err(|error| pipeline_inline_error(&error))?;
    let mut target = request.target.clone();
    let mut resolved_auth = vec![String::new(); auth.len()];
    let mut metadata = Vec::new();
    for header in prepared.resolved.headers {
        if header.name == TARGET_CARRIER {
            target = header.value;
        } else if let Some(index) = header
            .name
            .strip_prefix(AUTH_CARRIER)
            .and_then(|index| index.parse::<usize>().ok())
        {
            if let Some(slot) = resolved_auth.get_mut(index) {
                *slot = header.value;
            }
        } else {
            metadata.push(carrier_row(header.name, header.value));
        }
    }
    let message = match prepared.resolved.body {
        http_engine::RequestBody::Bytes(bytes) => {
            String::from_utf8(bytes).map_err(|_error| InlineError {
                message: String::from("The resolved message is not UTF-8 text."),
                fix: String::from("Check the variables the Message tab uses."),
            })?
        }
        _ => String::new(),
    };
    let resolved = GrpcRequest {
        target,
        metadata,
        message,
        auth: with_auth_fields(&request.auth, &resolved_auth),
        ..request.clone()
    };
    let mut secrets = prepared.secrets_used;
    for value in call_secrets_values(&resolved) {
        if !secrets.insert(value) {
            // Counted in `refused_count`, as `SecretValues::from_values` counts it.
        }
    }
    Ok(ResolvedCall {
        request: resolved,
        secrets,
    })
}

/// History keys for the call fields an HTTP-shaped row has no column for.
const HISTORY_SERVICE: &str = "grpc_service";
const HISTORY_METHOD: &str = "grpc_method";
const HISTORY_TLS: &str = "grpc_tls";
const HISTORY_DEADLINE_MS: &str = "grpc_deadline_ms";
const HISTORY_DESCRIPTOR_SOURCE: &str = "grpc_descriptor_source";

/// The request a gRPC call's History row records: the HTTP shape plus the service,
/// method, TLS switch, deadline and descriptor source. Never the message — History
/// keeps no payloads.
pub fn grpc_history_shape(request: &GrpcRequest) -> HttpRequest {
    let mut shape = http_shape(request);
    let extra = &mut shape.extra;
    extra.insert(
        HISTORY_SERVICE.to_string(),
        Value::from(request.service.clone()),
    );
    extra.insert(
        HISTORY_METHOD.to_string(),
        Value::from(request.method.clone()),
    );
    extra.insert(HISTORY_TLS.to_string(), Value::from(request.tls));
    if let Some(deadline) = request.deadline_ms {
        extra.insert(HISTORY_DEADLINE_MS.to_string(), Value::from(deadline));
    }
    if let Ok(source) = serde_json::to_value(&request.descriptor_source) {
        extra.insert(HISTORY_DESCRIPTOR_SOURCE.to_string(), source);
    }
    shape
}

/// The gRPC request a History row reopens as, under `id`. A row without the gRPC
/// fields reopens with a fresh request's defaults.
pub fn grpc_from_history(mut request: HttpRequest, id: ItemId) -> GrpcRequest {
    let mut take_string = |key: &str| match request.extra.remove(key) {
        Some(Value::String(value)) => value,
        _ => String::new(),
    };
    let service = take_string(HISTORY_SERVICE);
    let method = take_string(HISTORY_METHOD);
    let tls = !matches!(request.extra.remove(HISTORY_TLS), Some(Value::Bool(false)));
    let deadline_ms = request
        .extra
        .remove(HISTORY_DEADLINE_MS)
        .and_then(|value| value.as_u64());
    let descriptor_source = request
        .extra
        .remove(HISTORY_DESCRIPTOR_SOURCE)
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    GrpcRequest {
        id,
        name: request.name,
        target: request.url,
        service,
        method,
        message: String::new(),
        metadata: request.headers,
        auth: request.auth,
        deadline_ms,
        tls,
        descriptor_source,
        extra: BTreeMap::new(),
    }
}

impl GrpcEditor {
    /// An editor for `request`; it starts clean and loads its descriptors.
    pub fn new(request: GrpcRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace_root = window_root(window, cx);
        let had_file_in = file_in(&request.id, workspace_root.as_deref(), cx).map(|file| file.root);
        let target_input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("localhost:50051")
                .with_content_font()
                .without_focus_ring()
        });
        target_input.update(cx, |input, cx| input.set_text(&request.target, cx));
        let source_path_input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("protos/service.proto, protos/other.proto")
                .with_content_font()
                .in_field_box()
        });
        source_path_input.update(cx, |input, cx| {
            input.set_text(&source_path_text(&request.descriptor_source), cx)
        });
        let message_input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_line_numbers(true)
                .with_content_font()
                .with_placeholder(MESSAGE_HINT)
                // An empty editor shows a hint, not a numbered first line.
                .with_host_empty_state()
        });
        message_input.update(cx, |area, cx| area.set_text(&request.message, cx));
        message_input.read(cx).focus_handle(cx).tab_stop(true);
        let deadline_input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("No deadline")
                .with_content_font()
                .in_field_box()
        });
        if let Some(deadline) = request.deadline_ms {
            deadline_input.update(cx, |input, cx| input.set_text(&deadline.to_string(), cx));
        }
        let metadata = cx.new(|cx| KeyValueTable::new(KeyValueTableShape::Editable, cx));
        metadata.update(cx, |table, cx| {
            table.set_rows(request.metadata.clone(), window, cx)
        });
        let auth_tab = cx.new(|cx| AuthTab::new(&http_shape(&request), window, cx));
        let tab_bar = cx.new(|cx| {
            TabBar::new(cx).section().with_tabs(vec![
                Tab::new(
                    SharedString::new_static("grpc-tab-message"),
                    SharedString::new_static("Message"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-tab-metadata"),
                    SharedString::new_static("Metadata"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-tab-auth"),
                    SharedString::new_static("Auth"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-tab-settings"),
                    SharedString::new_static("Settings"),
                ),
            ])
        });
        let source = source_index(&request.descriptor_source);
        let source_bar = cx.new(|cx| {
            let mut bar = TabBar::new(cx).segmented().with_tabs(vec![
                Tab::new(
                    SharedString::new_static("grpc-source-reflection"),
                    SharedString::new_static("Server reflection"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-source-protos"),
                    SharedString::new_static(".proto files"),
                ),
                Tab::new(
                    SharedString::new_static("grpc-source-descriptor-set"),
                    SharedString::new_static("Descriptor set"),
                ),
            ]);
            bar.set_selected(source, cx);
            bar
        });
        let transport_bar = cx.new(|cx| {
            let mut bar = TabBar::new(cx).segmented().with_tabs(vec![
                Tab::new(
                    SharedString::new_static("grpc-transport-http2"),
                    SharedString::new_static(GrpcTransport::Http2.label()),
                ),
                Tab::new(
                    SharedString::new_static("grpc-transport-web"),
                    SharedString::new_static(GrpcTransport::GrpcWeb.label()),
                ),
            ]);
            bar.set_selected(GrpcTransport::of(&request).index(), cx);
            bar
        });
        let subscriptions = vec![
            cx.subscribe_in(&target_input, window, Self::on_target_event),
            cx.subscribe_in(&source_path_input, window, Self::on_source_path_event),
            cx.subscribe_in(&message_input, window, Self::on_message_event),
            cx.subscribe_in(&deadline_input, window, Self::on_deadline_event),
            cx.subscribe_in(&metadata, window, Self::on_metadata_event),
            cx.subscribe_in(&auth_tab, window, Self::on_auth_tab_event),
            cx.subscribe_in(&tab_bar, window, Self::on_tab_bar_event),
            cx.subscribe_in(&source_bar, window, Self::on_source_bar_event),
            cx.subscribe_in(&transport_bar, window, Self::on_transport_bar_event),
            cx.observe_global::<workspace::PaneSplits>(|_editor, cx| cx.notify()),
        ];
        let mut editor = Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            saved: request.clone(),
            draft: request,
            target_input,
            source_path_input,
            message_input,
            deadline_input,
            metadata,
            auth_tab,
            tab_bar,
            active_tab: MESSAGE_TAB_INDEX,
            source_bar,
            transport_bar,
            descriptors: Descriptors::Idle,
            pool: None,
            methods: Vec::new(),
            pending_load: None,
            reflection_timeouts: None,
            picker: None,
            picker_focus: cx.focus_handle().tab_stop(true),
            last_example: None,
            example_confirm_open: false,
            example_button_focus: cx.focus_handle().tab_stop(true),
            example_cancel_focus: cx.focus_handle().tab_stop(true),
            message_error: None,
            deadline_error: None,
            inline_error: None,
            pending_call: None,
            recording: None,
            last_response: None,
            response_view: cx.new(ResponseView::new),
            secret_sources: SecretSources::default(),
            scopes: Arc::new(ScopeStack::new()),
            binding: SessionBinding::default(),
            offers_plaintext: false,
            paths_confirmed: had_file_in.is_none(),
            workspace_root,
            save_root: None,
            had_file_in,
            file_gone: false,
            split_focus: cx.focus_handle().tab_stop(true),
            stream: grpc_streaming::GrpcStream::new(window, cx),
            proto_import: proto_import::ProtoImport::default(),
            definition: grpc_definition::DefinitionPanel::new(window, cx),
            _subscriptions: subscriptions,
        };
        editor.start_load(None, cx);
        editor
    }

    pub fn draft(&self) -> &GrpcRequest {
        &self.draft
    }

    pub fn target_input(&self) -> &Entity<TextInput> {
        &self.target_input
    }

    pub fn message_input(&self) -> &Entity<TextArea> {
        &self.message_input
    }

    pub fn metadata(&self) -> &Entity<KeyValueTable> {
        &self.metadata
    }

    pub fn response_view(&self) -> &Entity<ResponseView> {
        &self.response_view
    }

    pub fn descriptors(&self) -> &Descriptors {
        &self.descriptors
    }

    /// Every method the loaded descriptors offer, sorted by service then method.
    pub fn methods(&self) -> &[MethodInfo] {
        &self.methods
    }

    pub fn message_error(&self) -> Option<&MessageError> {
        self.message_error.as_ref()
    }

    pub fn inline_error(&self) -> Option<&InlineError> {
        self.inline_error.as_ref()
    }

    /// The outcome of the last call that reached a status.
    pub fn last_response(&self) -> Option<&GrpcResponse> {
        self.last_response.as_ref()
    }

    pub fn is_invoking(&self) -> bool {
        self.pending_call.is_some() || self.is_streaming()
    }

    pub fn is_picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// The keychain secrets resolve through (the scope wire sets it).
    pub fn set_secret_sources(&mut self, sources: SecretSources, cx: &mut Context<Self>) {
        self.auth_tab
            .update(cx, |tab, _| tab.set_secret_sources(sources.clone()));
        self.secret_sources = sources;
        self.reload_if_templated(cx);
        cx.notify();
    }

    /// What the target, metadata, auth and message resolve against (the scope wire
    /// sets it beside the secret sources).
    pub fn set_scopes(&mut self, scopes: ScopeStack, cx: &mut Context<Self>) {
        self.scopes = Arc::new(scopes);
        let scopes = self.scopes.clone();
        self.auth_tab
            .update(cx, |tab, cx| tab.set_scopes(scopes, cx));
        self.reload_if_templated(cx);
        cx.notify();
    }

    /// Reflection dials the resolved target with the resolved metadata, so new scopes
    /// reload it when either holds a `{{variable}}`.
    fn reload_if_templated(&mut self, cx: &mut Context<Self>) {
        let templated = self.draft.target.contains("{{")
            || self.draft.metadata.iter().any(|row| {
                row.key.contains("{{")
                    || row
                        .value
                        .as_deref()
                        .is_some_and(|value| value.contains("{{"))
            });
        if templated && source_index(&self.draft.descriptor_source) == REFLECTION_SOURCE_INDEX {
            self.start_load(None, cx);
        }
    }

    /// A tab opened from a History row recorded in the folder `origin` names, bound by
    /// the HTTP tab's History rule; idle, never invoked.
    pub fn from_history(
        request: GrpcRequest,
        origin: HistoryOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binding: SessionBinding::from_history(OpenedFromHistory::new(Some(origin))),
            ..Self::new(request, window, cx)
        }
    }

    /// A tab opened from a History row that recorded no folder: bound to the open
    /// workspace, as `RequestEditor::from_unkeyed_history`.
    pub fn from_unkeyed_history(
        request: GrpcRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binding: SessionBinding::from_history(OpenedFromHistory::new(None)),
            ..Self::new(request, window, cx)
        }
    }

    /// Test hook: the call Invoke would dial now — target, metadata, auth and message
    /// resolved against the tab's scopes, its secrets read from its keychain — so a test
    /// sees what the scope wire gave the tab without a server. Reads the keychain, so app
    /// code goes through [`Self::invoke`], which resolves off the foreground.
    pub fn resolve_for_test(&self) -> Result<GrpcRequest, InlineError> {
        resolve_grpc(&self.draft, &self.scopes, &self.secret_sources).map(|call| call.request)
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
            cx.notify();
        }
    }

    /// Bind this tab to the workspace whose installation key is `installation_key`
    /// (`None`: unbound): its calls' History rows record it.
    pub fn bind_installation_key(&mut self, installation_key: Option<String>) {
        self.binding.set_installation_key(installation_key);
    }

    /// The notice's Connect: asks through the connect confirm; binding never invokes.
    pub fn connect_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.binding
            .workspace_connect()
            .connect_then(window, cx, |_window, _cx| {});
    }

    /// Whether the shown error is a TLS handshake that failed against a bare
    /// `host:port`, with "Retry without TLS" beside it.
    pub fn offers_plaintext(&self) -> bool {
        self.offers_plaintext
    }

    /// "Retry without TLS": turn TLS off, which reloads reflection; when the call was
    /// what failed and the definitions stay loaded, invoke again.
    pub fn retry_without_tls(&mut self, cx: &mut Context<Self>) {
        self.offers_plaintext = false;
        self.set_tls(false, cx);
        if self.pool.is_some() {
            self.invoke(cx);
        }
    }

    pub fn focus_url_bar(&self, window: &mut Window, cx: &mut App) {
        let handle = self.target_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// An edit makes the last call's failure stale.
    fn draft_edited(&mut self, cx: &mut Context<Self>) {
        self.inline_error = None;
        self.offers_plaintext = false;
        cx.notify();
    }

    fn on_target_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                let target = self.target_input.read(cx).text();
                if target == self.draft.target {
                    return;
                }
                self.abandon_stream(cx);
                self.draft.target = target;
                self.draft_edited(cx);
                if source_index(&self.draft.descriptor_source) == REFLECTION_SOURCE_INDEX {
                    self.start_load(Some(RELOAD_DELAY), cx);
                }
            }
            TextInputEvent::Submitted => self.invoke(cx),
        }
    }

    fn on_source_path_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let text = self.source_path_input.read(cx).text();
        let changed = match &mut self.draft.descriptor_source {
            DescriptorSource::Reflection { .. } => false,
            DescriptorSource::ProtoFiles { files, .. } => {
                let parsed: Vec<String> = text
                    .split(',')
                    .map(str::trim)
                    .filter(|file| !file.is_empty())
                    .map(str::to_string)
                    .collect();
                let changed = *files != parsed;
                *files = parsed;
                changed
            }
            DescriptorSource::DescriptorSet { path, .. } => {
                let changed = *path != text;
                *path = text;
                changed
            }
        };
        if changed {
            self.paths_confirmed = true;
            self.draft_edited(cx);
            self.start_load(Some(RELOAD_DELAY), cx);
        }
    }

    fn on_message_event(
        &mut self,
        _input: &Entity<TextArea>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let message = self.message_input.read(cx).text();
        if message == self.draft.message {
            return;
        }
        self.draft.message = message;
        self.validate_message();
        self.draft_edited(cx);
    }

    fn on_deadline_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let text = self.deadline_input.read(cx).text();
        let text = text.trim();
        if text.is_empty() {
            self.deadline_error = None;
            self.draft.deadline_ms = None;
        } else {
            match text.parse::<u64>() {
                Ok(deadline) => {
                    self.deadline_error = None;
                    self.draft.deadline_ms = Some(deadline);
                }
                Err(_) => {
                    self.deadline_error = Some(SharedString::new_static(
                        "Enter the deadline in milliseconds, e.g. 5000.",
                    ));
                }
            }
        }
        self.draft_edited(cx);
    }

    fn on_metadata_event(
        &mut self,
        _table: &Entity<KeyValueTable>,
        event: &KeyValueTableEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            KeyValueTableEvent::RowsChanged => {
                self.draft.metadata = self.metadata.read(cx).rows();
            }
        }
        self.draft_edited(cx);
    }

    fn on_auth_tab_event(
        &mut self,
        _auth_tab: &Entity<AuthTab>,
        event: &AuthTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            AuthTabEvent::AuthChanged => {
                self.draft.auth = self.auth_tab.read(cx).auth();
                self.draft_edited(cx);
            }
            AuthTabEvent::OAuth2Token(_) => {
                self.inline_error = Some(InlineError {
                    message: String::from("gRPC requests can't obtain OAuth 2.0 tokens."),
                    fix: String::from("Choose Bearer, Basic or API key on the Auth tab."),
                });
                cx.notify();
            }
        }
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

    fn on_source_bar_event(
        &mut self,
        _bar: &Entity<TabBar>,
        event: &TabBarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        self.set_source(index, window, cx);
    }

    /// Switch the descriptor source to the Schema row's `index`, keeping the other
    /// source's fields of the request it came with.
    pub fn set_source(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if source_index(&self.draft.descriptor_source) == index {
            return;
        }
        self.draft.descriptor_source = match index {
            PROTO_SOURCE_INDEX => DescriptorSource::ProtoFiles {
                files: Vec::new(),
                import_paths: Vec::new(),
                extra: BTreeMap::new(),
            },
            DESCRIPTOR_SET_SOURCE_INDEX => DescriptorSource::DescriptorSet {
                path: String::new(),
                extra: BTreeMap::new(),
            },
            _ => DescriptorSource::default(),
        };
        self.paths_confirmed = true;
        self.source_bar
            .update(cx, |bar, cx| bar.set_selected(index, cx));
        let text = source_path_text(&self.draft.descriptor_source);
        self.source_path_input
            .update(cx, |input, cx| input.set_text(&text, cx));
        if index != REFLECTION_SOURCE_INDEX {
            let handle = self.source_path_input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        self.draft_edited(cx);
        self.start_load(None, cx);
    }

    fn on_transport_bar_event(
        &mut self,
        _bar: &Entity<TabBar>,
        event: &TabBarEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = match event {
            TabBarEvent::Selected { index } | TabBarEvent::Activated { index } => *index,
        };
        self.set_transport(GrpcTransport::from_index(index), cx);
    }

    /// The transport calls go over.
    pub fn transport(&self) -> GrpcTransport {
        GrpcTransport::of(&self.draft)
    }

    /// Choose the transport; it is saved in the request's settings map.
    pub fn set_transport(&mut self, transport: GrpcTransport, cx: &mut Context<Self>) {
        if self.transport() == transport {
            return;
        }
        transport.apply(&mut self.draft);
        self.transport_bar
            .update(cx, |bar, cx| bar.set_selected(transport.index(), cx));
        self.inline_error = None;
        self.draft_edited(cx);
    }

    /// Why the chosen method cannot be invoked over the chosen transport.
    pub fn invoke_refusal(&self) -> Option<&'static str> {
        self.chosen_method()
            .and_then(|method| web_refusal(self.transport(), method.kind))
    }

    /// The persistent flag beside Invoke while this request goes without TLS, as HTTP's
    /// "TLS verification off" badge: the setting lives in another tab, the risk here.
    fn render_plaintext_flag(&self) -> Option<AnyElement> {
        if !is_plaintext(&self.draft) {
            return None;
        }
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    GRPC_PLAINTEXT_FLAG_SELECTOR,
                )))
                .debug_selector(|| GRPC_PLAINTEXT_FLAG_SELECTOR.to_string())
                .flex_none()
                .role(Role::Status)
                .aria_label(SharedString::new_static(
                    "Warning: this call goes without TLS, unencrypted",
                ))
                .tooltip(
                    Tooltip::text(SharedString::new_static(
                        "TLS is off for this request: the call and its metadata go unencrypted \
                     over plaintext HTTP/2",
                    ))
                    .builder(),
                )
                .child(
                    Badge::new(SharedString::new_static("Plaintext"))
                        .severity(Severity::Warning)
                        .icon(IconName::TriangleAlert),
                )
                .into_any_element(),
        )
    }

    fn set_tls(&mut self, tls: bool, cx: &mut Context<Self>) {
        if self.draft.tls == tls {
            return;
        }
        self.draft.tls = tls;
        self.draft_edited(cx);
        if source_index(&self.draft.descriptor_source) == REFLECTION_SOURCE_INDEX {
            self.start_load(None, cx);
        }
    }

    /// The chosen method, when the loaded descriptors have it.
    fn chosen_method(&self) -> Option<&MethodInfo> {
        self.methods.iter().find(|method| {
            method.service == self.draft.service && method.method == self.draft.method
        })
    }

    fn input_descriptor(&self) -> Option<MessageDescriptor> {
        input_descriptor(self.pool.as_ref()?, &self.draft.service, &self.draft.method)
    }

    /// Check the message against the chosen method's input type. An empty editor says
    /// nothing until Invoke.
    fn validate_message(&mut self) {
        self.message_error = match self.input_descriptor() {
            Some(descriptor) if !self.draft.message.trim().is_empty() => {
                message_json::parse(&self.draft.message, &descriptor).err()
            }
            _ => None,
        };
    }

    /// Pick `service/method`. An empty message, or one still equal to the last example,
    /// becomes the new method's example; a hand-edited message is kept.
    pub fn choose_method(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(method) = self.methods.get(index).cloned() else {
            return;
        };
        self.close_picker(window, cx);
        if method.service != self.draft.service || method.method != self.draft.method {
            self.abandon_stream(cx);
        }
        self.draft.service = method.service;
        self.draft.method = method.method;
        let untouched = self.draft.message.trim().is_empty()
            || self.last_example.as_deref() == Some(self.draft.message.as_str());
        if untouched {
            self.generate_example(cx);
        }
        self.validate_message();
        self.refresh_definition();
        self.draft_edited(cx);
    }

    /// The "Use example message" button: a hand-edited message is replaced only once
    /// the user confirms; an empty one, or the last example, is replaced at once.
    pub fn request_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message_input.read(cx).text();
        let hand_edited =
            !message.trim().is_empty() && self.last_example.as_deref() != Some(message.as_str());
        if hand_edited && self.input_descriptor().is_some() {
            self.example_confirm_open = true;
            window.focus(&self.example_cancel_focus, cx);
            cx.notify();
        } else {
            self.generate_example(cx);
        }
    }

    pub fn is_example_confirm_open(&self) -> bool {
        self.example_confirm_open
    }

    /// Answer the example confirm: `replace` fills the example; either way focus goes
    /// back to the button.
    pub fn answer_example_confirm(
        &mut self,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.example_confirm_open {
            return;
        }
        self.example_confirm_open = false;
        if replace {
            self.generate_example(cx);
        }
        window.focus(&self.example_button_focus, cx);
        cx.notify();
    }

    fn render_example_confirm(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.example_confirm_open {
            return None;
        }
        let confirm = cx.entity().downgrade();
        let cancel = confirm.clone();
        let answer =
            |editor: &WeakEntity<Self>, replace: bool, window: &mut Window, cx: &mut App| {
                // An error means the tab closed under the popover.
                editor
                    .update(cx, |editor, cx| {
                        editor.answer_example_confirm(replace, window, cx)
                    })
                    .ok();
            };
        Some(
            ConfirmPopover::new(
                "grpc-example-confirm",
                "Replace the message with an example? Your edits are lost.",
                "Replace",
                self.example_cancel_focus.clone(),
                move |window, cx| answer(&confirm, true, window, cx),
                move |window, cx| answer(&cancel, false, window, cx),
            )
            .anchor(cx),
        )
    }

    /// "Use example message": fill the editor with an example of the input type.
    pub fn generate_example(&mut self, cx: &mut Context<Self>) {
        let Some(descriptor) = self.input_descriptor() else {
            self.inline_error = Some(InlineError {
                message: String::from("Pick a method to generate its example message."),
                fix: String::from("Load the service definitions, then choose a method."),
            });
            cx.notify();
            return;
        };
        let example = message_json::example(&descriptor);
        self.message_input
            .update(cx, |area, cx| area.set_text(&example, cx));
        self.draft.message = example.clone();
        self.last_example = Some(example);
        self.validate_message();
        self.draft_edited(cx);
    }

    fn handle_send(&mut self, _: &Send, _window: &mut Window, cx: &mut Context<Self>) {
        if self.stream_accepts_messages() {
            self.send_stream_message(cx);
            return;
        }
        self.invoke(cx);
    }

    fn handle_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.example_confirm_open {
            self.answer_example_confirm(false, window, cx);
            return;
        }
        if self.picker.is_some() {
            self.close_picker(window, cx);
            return;
        }
        if !self.is_invoking() {
            cx.propagate();
            return;
        }
        self.cancel(cx);
    }

    fn handle_focus_url_bar(
        &mut self,
        _: &FocusUrlBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_url_bar(window, cx);
    }

    fn handle_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    /// Save the draft as a `.grpc.json` item through `save`'s one path.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        save_tab(self, window, cx);
    }

    fn fail_before_call(&mut self, message: &str, fix: &str, cx: &mut Context<Self>) {
        self.inline_error = Some(InlineError {
            message: message.to_string(),
            fix: fix.to_string(),
        });
        cx.notify();
    }

    /// Invoke the chosen unary method with the message. A message that does not match
    /// its type stops it before anything goes out; the Message tab comes forward.
    pub fn invoke(&mut self, cx: &mut Context<Self>) {
        if self.is_invoking() {
            return;
        }
        self.inline_error = None;
        let Some(pool) = self.pool.clone() else {
            let fix = match &self.descriptors {
                Descriptors::Loading => "Wait for the service definitions to load.",
                _ => "Load the service definitions via Server reflection or .proto files.",
            };
            self.fail_before_call("There are no service definitions to call with.", fix, cx);
            return;
        };
        let Some(method) = self.chosen_method().cloned() else {
            self.fail_before_call(
                "Pick a method to invoke.",
                "Open the method picker next to the target.",
                cx,
            );
            return;
        };
        if let Some(error) = self.deadline_error.clone() {
            self.fail_before_call(&error, "Fix the deadline on the Settings tab.", cx);
            return;
        }
        if let Some(reason) = web_refusal(self.transport(), method.kind) {
            self.fail_before_call(reason, "Choose gRPC (HTTP/2) under Transport.", cx);
            return;
        }
        // A client or bidirectional stream sends the message only on Send.
        if matches!(method.kind, MethodKind::ClientStreaming | MethodKind::Bidi) {
            self.message_error = None;
            self.start_streaming(method, pool, cx);
            return;
        }
        // A `{{variable}}` may stand where JSON needs a value: the call checks the
        // resolved message instead.
        if !self.draft.message.contains("{{")
            && let Some(descriptor) = self.input_descriptor()
            && let Err(error) = message_json::parse(&self.draft.message, &descriptor)
        {
            self.message_error = Some(error);
            self.active_tab = MESSAGE_TAB_INDEX;
            self.tab_bar
                .update(cx, |bar, cx| bar.set_selected(MESSAGE_TAB_INDEX, cx));
            cx.notify();
            return;
        }
        let web = self.transport() == GrpcTransport::GrpcWeb;
        let kind = method.kind;
        if method.kind == MethodKind::ServerStreaming && !web {
            self.start_streaming(method, pool, cx);
            return;
        }

        let draft = self.draft.clone();
        let scopes = self.scopes.clone();
        let sources = self.secret_sources.clone();
        let store = sources.store.clone();
        let network = settings::network_settings(cx);
        let installation_key = self.binding.installation_key().map(str::to_owned);
        self.offers_plaintext = false;
        self.response_view.update(cx, |view, cx| view.clear(cx));
        self.pending_call = Some(cx.spawn(async move |this, cx| {
            // `prepare` reads the keychain: off the foreground.
            let resolved = cx
                .background_spawn({
                    let draft = draft.clone();
                    async move { resolve_grpc(&draft, &scopes, &sources) }
                })
                .await;
            let resolved = match resolved {
                Ok(resolved) => resolved,
                Err(error) => {
                    if this
                        .update(cx, |editor, cx| {
                            editor.pending_call = None;
                            editor.fail_before_call(&error.message, &error.fix, cx);
                        })
                        .is_err()
                    {
                        // The tab closed while the call resolved.
                    }
                    return;
                }
            };
            let Ok(call) = this.update(cx, |editor, cx| {
                let mut recording = SessionRecording::new(
                    PROTOCOL,
                    &resolved.request.target,
                    grpc_history_shape(&draft),
                    resolved.secrets.clone(),
                )
                .recorded_in(installation_key);
                recording.record(&SessionEvent::Connecting {
                    target: resolved.request.target.clone(),
                });
                recording.record(&SessionEvent::Sent(json_message(&resolved.request.message)));
                recording.publish(cx);
                editor.recording = Some(recording);
                let request = resolved.request;
                Tokio::spawn(cx, async move {
                    if !web {
                        return call_unary(&request, &pool, &network, Some(store)).await;
                    }
                    let outcome = if kind == MethodKind::ServerStreaming {
                        grpc_web::call_server_streaming(&request, &pool, &network, Some(store))
                            .await
                            .map(collected_stream)
                    } else {
                        grpc_web::call_unary(&request, &pool, &network, Some(store)).await
                    };
                    outcome.map_err(|error| match error {
                        GrpcWebError::Grpc(error) => error,
                        // Refused before the call; kept as a connect error should it slip by.
                        refused @ GrpcWebError::ClientStreamingUnsupported { .. } => {
                            GrpcError::Connect(refused.to_string())
                        }
                    })
                })
            }) else {
                return;
            };
            let result = call.await;
            if this
                .update(cx, |editor, cx| editor.finish_call(result, cx))
                .is_err()
            {
                // The tab closed while the call was in flight.
            }
        }));
        cx.notify();
    }

    /// Cancel the call in flight; the session ends as the client's.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_streaming() {
            self.cancel_stream(cx);
            return;
        }
        if self.pending_call.take().is_none() {
            return;
        }
        if let Some(mut recording) = self.recording.take() {
            recording.record(&SessionEvent::Closed {
                reason: CloseReason::Client,
            });
            recording.finish(cx);
        }
        self.response_view.update(cx, |view, cx| {
            view.set_error(http_engine::TransportError::Cancelled, cx)
        });
        cx.notify();
    }

    fn finish_call(
        &mut self,
        result: Result<Result<GrpcResponse, GrpcError>, impl std::fmt::Display>,
        cx: &mut Context<Self>,
    ) {
        self.pending_call = None;
        let mut recording = self.recording.take();
        let mut record = |event: SessionEvent| {
            if let Some(recording) = recording.as_mut() {
                recording.record(&event);
            }
        };
        match result {
            Ok(Ok(response)) => {
                record(SessionEvent::Connected {
                    details: ConnectionDetails {
                        request_headers: Vec::new(),
                        // gRPC has no handshake status: HTTP/2 always answers 200 and the
                        // call's outcome is its grpc-status, which the Ended row reports.
                        response_status: None,
                        response_headers: response.headers.clone(),
                        protocol: Some(String::from(match self.transport() {
                            GrpcTransport::Http2 => "h2",
                            GrpcTransport::GrpcWeb => "grpc-web",
                        })),
                    },
                });
                if let Some(reply) = &response.message_json {
                    record(SessionEvent::Received(json_message(reply)));
                }
                record(SessionEvent::Closed {
                    reason: CloseReason::Server {
                        code: u16::try_from(response.status.code).ok(),
                        reason: response.status.message.clone(),
                    },
                });
                self.last_response = Some(response.clone());
                self.response_view
                    .update(cx, |view, cx| view.set_grpc_response(response, cx));
            }
            Ok(Err(error)) => {
                record(SessionEvent::Error(SessionError {
                    message: error.to_string(),
                }));
                record(SessionEvent::Closed {
                    reason: CloseReason::Lost,
                });
                if is_tls_handshake_failure(&self.draft, &error) {
                    self.offers_plaintext = true;
                    self.inline_error = Some(tls_handshake_error(&self.draft.target));
                } else {
                    self.inline_error = Some(InlineError {
                        message: error.to_string(),
                        fix: suggested_fix(&error),
                    });
                }
                match error {
                    GrpcError::Message(error) => self.message_error = Some(error),
                    GrpcError::Transport(error) => {
                        self.response_view
                            .update(cx, |view, cx| view.set_error(error, cx));
                    }
                    _ => self.response_view.update(cx, |view, cx| view.clear(cx)),
                }
            }
            Err(error) => {
                let message = format!("The call stopped before it finished: {error}");
                record(SessionEvent::Error(SessionError {
                    message: message.clone(),
                }));
                record(SessionEvent::Closed {
                    reason: CloseReason::Lost,
                });
                self.inline_error = Some(InlineError {
                    message,
                    fix: String::from("Invoke again."),
                });
            }
        }
        if let Some(recording) = recording {
            recording.finish(cx);
        }
        cx.notify();
    }

    fn render_url_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let picker = self.render_picker(cx);
        let colors = cx.theme().colors();
        let in_flight = self.is_invoking();
        let refusal = self.invoke_refusal();
        let chosen: SharedString = if self.draft.method.is_empty() {
            SharedString::new_static("Select a method")
        } else {
            format!("{} / {}", self.draft.service, self.draft.method).into()
        };
        let trigger = div()
            .flex_none()
            .debug_selector(|| GRPC_METHOD_TRIGGER_SELECTOR.to_string())
            .child(
                Button::new(ElementId::from(&self.picker_focus), chosen)
                    .style(ButtonStyle::Outlined)
                    .size(ButtonSize::Large)
                    .content_font()
                    .aria_expanded(self.picker.is_some())
                    .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
                    .tooltip(Tooltip::text("Choose the service and method to call"))
                    .focus_handle(self.picker_focus.clone())
                    .on_click(cx.listener(|this, _event, window, cx| {
                        if this.picker.is_some() {
                            this.close_picker(window, cx);
                        } else {
                            this.open_picker(window, cx);
                        }
                    })),
            );
        h_flex()
            .relative()
            .children(picker)
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .min_w_0()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px_to_rems(CONTROL_HEIGHT_PX))
                    .border_1()
                    .border_color(colors.border)
                    .rounded_sm()
                    .bg(colors.editor_background)
                    .child(
                        h_flex()
                            .flex_none()
                            .h_full()
                            .items_center()
                            .px(DynamicSpacing::Base06.rems(cx))
                            .border_r_1()
                            .border_color(colors.border)
                            .child(
                                div()
                                    .font_buffer(cx)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_ui_size(TextSize::Default, cx)
                                    .text_color(Color::Accent.color(cx))
                                    .child(SharedString::new_static("gRPC")),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(DynamicSpacing::Base04.rems(cx))
                            .child(self.target_input.clone()),
                    ),
            )
            .child(trigger)
            .children(in_flight.then(|| {
                Label::new(SharedString::new_static("Invoking…"))
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            }))
            .children(self.render_plaintext_flag())
            .child(
                div()
                    .debug_selector(|| GRPC_INVOKE_SELECTOR.to_string())
                    .child(
                        Button::new(
                            "grpc-invoke",
                            SharedString::new_static(if in_flight { "Cancel" } else { "Invoke" }),
                        )
                        .style(if in_flight {
                            ButtonStyle::Outlined
                        } else {
                            ButtonStyle::Filled
                        })
                        .size(ButtonSize::Large)
                        .when(!in_flight, |button| {
                            button.start_icon(Icon::new(IconName::Play))
                        })
                        .disabled(!in_flight && refusal.is_some())
                        .tooltip(match (in_flight, refusal) {
                            (true, _) => Tooltip::for_action("Cancel the call in flight", &Cancel),
                            (false, Some(reason)) => Tooltip::text(reason),
                            (false, None) => Tooltip::for_action("Invoke the method", &Send),
                        })
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                if this.is_invoking() {
                                    this.cancel(cx);
                                } else {
                                    this.invoke(cx);
                                }
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    fn render_schema_row(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let source = source_index(&self.draft.descriptor_source);
        let status: Option<AnyElement> = match &self.descriptors {
            Descriptors::Idle => None,
            Descriptors::Loading => Some(
                h_flex()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .items_center()
                    .child(
                        Label::new(SharedString::new_static("Loading…"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        div()
                            .debug_selector(|| GRPC_DESCRIPTOR_CANCEL_SELECTOR.to_string())
                            .child(
                                Button::new(
                                    GRPC_DESCRIPTOR_CANCEL_SELECTOR,
                                    SharedString::new_static("Cancel"),
                                )
                                .size(ButtonSize::Compact)
                                .tooltip(Tooltip::text("Stop loading the service definitions"))
                                .on_click(
                                    cx.listener(|this, _event, _window, cx| this.cancel_load(cx)),
                                ),
                            ),
                    )
                    .into_any_element(),
            ),
            Descriptors::Loaded => {
                let services = self
                    .pool
                    .as_ref()
                    .map(|pool| pool.services().count())
                    .unwrap_or_default();
                Some(
                    Badge::new(SharedString::from(if services == 1 {
                        String::from("1 service")
                    } else {
                        format!("{services} services")
                    }))
                    .into_any_element(),
                )
            }
            Descriptors::Failed(_) => None,
        };
        h_flex()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                Label::new(SharedString::new_static("Schema"))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(div().flex_none().child(self.source_bar.clone()))
            .when(source != REFLECTION_SOURCE_INDEX, |row| {
                row.child(
                    field_box(&self.source_path_input.focus_handle(cx), window, cx)
                        .debug_selector(|| GRPC_SOURCE_PATH_FIELD_SELECTOR.to_string())
                        .flex_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.source_path_input.clone()),
                        ),
                )
            })
            .children(status)
            .into_any_element()
    }

    fn render_descriptor_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Descriptors::Failed(message) = &self.descriptors else {
            return None;
        };
        let reflection = source_index(&self.draft.descriptor_source) == REFLECTION_SOURCE_INDEX;
        let message = if reflection && self.transport() == GrpcTransport::GrpcWeb {
            format!("{message} {REFLECTION_OVER_WEB_FIX}")
        } else {
            message.clone()
        };
        Some(
            h_flex()
                .min_w_0()
                .gap(DynamicSpacing::Base06.rems(cx))
                .child(div().flex_1().min_w_0().child(error_row(
                    GRPC_DESCRIPTOR_ERROR_SELECTOR,
                    SharedString::from(message),
                    cx,
                )))
                .child(
                    Button::new("grpc-descriptor-retry", SharedString::new_static("Retry"))
                        .size(ButtonSize::Compact)
                        .tooltip(Tooltip::text("Load the service definitions again"))
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.load_descriptors(cx)),
                        ),
                )
                .when(self.offers_plaintext, |row| {
                    row.child(retry_plaintext_button(
                        "grpc-descriptor-retry-plaintext",
                        cx,
                    ))
                })
                .when(reflection, |row| {
                    row.child(
                        Button::new(
                            "grpc-import-protos",
                            SharedString::new_static("Import .proto files"),
                        )
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Outlined)
                        .tooltip(Tooltip::text(
                            "Load the service definitions from .proto files",
                        ))
                        .on_click(cx.listener(
                            |this, _event, window, cx| this.import_proto_files(window, cx),
                        )),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_inline_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let error = self.inline_error.as_ref()?;
        Some(
            v_flex()
                .id(ElementId::Name(SharedString::new_static(
                    GRPC_INLINE_ERROR_SELECTOR,
                )))
                .debug_selector(|| GRPC_INLINE_ERROR_SELECTOR.to_string())
                .role(Role::Status)
                .aria_label(SharedString::from(format!(
                    "{} {}",
                    error.message, error.fix
                )))
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(
                    Label::new(SharedString::from(error.message.clone()))
                        .size(LabelSize::Small)
                        .color(Color::Error),
                )
                .child(
                    Label::new(SharedString::from(error.fix.clone()))
                        .size(LabelSize::Small)
                        .color(Color::Hint),
                )
                .when(self.offers_plaintext, |column| {
                    column.child(
                        h_flex().child(retry_plaintext_button("grpc-call-retry-plaintext", cx)),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_message_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let stream_controls = self.render_stream_controls(cx);
        let definition_toggle = self.render_definition_toggle(cx);
        let definition_panel = self.render_definition_panel(cx);
        let colors = cx.theme().colors();
        let input_name = self
            .chosen_method()
            .map(|method| short_name(&method.input).to_string());
        v_flex()
            .size_full()
            .min_h_0()
            .gap(DynamicSpacing::Base04.rems(cx))
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(
                        Label::new(SharedString::new_static("Request message (JSON)"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .children(input_name.map(|name| {
                        div()
                            .min_w_0()
                            .font_buffer(cx)
                            .text_ui_size(TextSize::Small, cx)
                            .text_color(Color::Info.color(cx))
                            .truncate()
                            .child(SharedString::from(name))
                    }))
                    .child(div().flex_1())
                    .children(stream_controls)
                    .child(definition_toggle)
                    .child(
                        div().relative().debug_selector(|| GRPC_USE_EXAMPLE_SELECTOR.to_string()).child(Button::new(
                            "grpc-use-example",
                            SharedString::new_static("Use example message"),
                        )
                        .size(ButtonSize::Compact)
                        .focus_handle(self.example_button_focus.clone())
                        .tooltip(Tooltip::text(
                            "Replace the message with an example of the method's input type",
                        ))
                        .on_click(
                            cx.listener(|this, _event, window, cx| this.request_example(window, cx)),
                        ))
                        .children(self.render_example_confirm(cx)),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_start()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_h_0()
                            .min_w_0()
                            .border_1()
                            .border_color(colors.border)
                            .rounded_sm()
                            .relative()
                            .child(self.message_input.clone())
                            .when(self.draft.message.is_empty(), |frame| {
                                frame.child(render_message_hint(cx))
                            }),
                    )
                    .children(definition_panel),
            )
            .children(self.message_error.as_ref().map(|error| {
                error_row(
                    GRPC_MESSAGE_ERROR_SELECTOR,
                    SharedString::from(error.to_string()),
                    cx,
                )
            }))
            .into_any_element()
    }

    fn render_settings_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .items_center()
                    .child(
                        Label::new(SharedString::new_static("Transport"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(div().flex_none().child(self.transport_bar.clone())),
            )
            .children(self.invoke_refusal().map(|reason| {
                Label::new(SharedString::new_static(reason))
                    .size(LabelSize::Small)
                    .color(Color::Warning)
            }))
            .child(
                Toggle::new(
                    "grpc-tls",
                    SharedString::new_static("Use TLS (off: plaintext HTTP/2 for local servers)"),
                    ToggleState::from(self.draft.tls),
                )
                .kind(ToggleKind::Switch)
                .on_change({
                    let editor = cx.weak_entity();
                    move |state, _window, cx| {
                        if editor
                            .update(cx, |editor, cx| editor.set_tls(state.is_selected(), cx))
                            .is_err()
                        {
                            // The tab closed under the click.
                        }
                    }
                }),
            )
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .items_center()
                    .child(
                        Label::new(SharedString::new_static("Deadline (ms)"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        field_box(&self.deadline_input.focus_handle(cx), window, cx)
                            .debug_selector(|| GRPC_DEADLINE_FIELD_SELECTOR.to_string())
                            .w(px_to_rems(160.))
                            .child(div().flex_1().min_w_0().child(self.deadline_input.clone())),
                    ),
            )
            .children(
                self.deadline_error
                    .clone()
                    .map(|error| error_row("grpc-deadline-error", error, cx)),
            )
            .into_any_element()
    }
}
/// The empty message editor's hint, in the UI font: it is not the message's first line.
/// It takes no clicks, so a click still lands in the editor under it.
fn render_message_hint(cx: &App) -> impl IntoElement {
    div()
        .debug_selector(|| GRPC_MESSAGE_HINT_SELECTOR.to_string())
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .p(DynamicSpacing::Base08.rems(cx))
        .child(
            Label::new(SharedString::new_static(MESSAGE_HINT))
                .size(LabelSize::Small)
                .color(Color::Placeholder),
        )
}

/// A status line: an error icon and a message that wraps.
fn error_row(selector: &'static str, message: SharedString, cx: &App) -> AnyElement {
    h_flex()
        .id(ElementId::Name(SharedString::new_static(selector)))
        .debug_selector(move || selector.to_string())
        .role(Role::Status)
        .aria_label(message.clone())
        .min_w_0()
        .gap(DynamicSpacing::Base02.rems(cx))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(IconSize::Small)
                .color(Color::Error),
        )
        .child(
            div().flex_1().min_w_0().child(
                Label::new(message)
                    .size(LabelSize::Small)
                    .color(Color::Error),
            ),
        )
        .into_any_element()
}

/// "Retry without TLS" beside a TLS handshake failure (`tls_handshake_error`).
fn retry_plaintext_button(id: &'static str, cx: &mut Context<GrpcEditor>) -> AnyElement {
    Button::new(id, SharedString::new_static("Retry without TLS"))
        .size(ButtonSize::Compact)
        .style(ButtonStyle::Outlined)
        .tooltip(Tooltip::text(
            "Turn TLS off for this request and try again in plaintext",
        ))
        .on_click(cx.listener(|this, _event, _window, cx| this.retry_without_tls(cx)))
        .into_any_element()
}

impl SavesToFile for GrpcEditor {
    fn draft_request(&self) -> Request {
        Request::Grpc(self.draft.clone())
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

    /// No up-front refusal: every save asks the disk (`save::land_save`).
    fn refusal(&self) -> Option<String> {
        None
    }

    fn mark_gone(&mut self, cx: &mut Context<Self>) {
        self.file_gone = true;
        cx.notify();
    }

    fn adopt_written(&mut self, written: Request, cx: &mut Context<Self>) {
        let Request::Grpc(written) = written else {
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
    }
}

impl Focusable for GrpcEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl workspace::Item for GrpcEditor {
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

    fn search_summary(&self, _cx: &App) -> Option<workspace::SearchSummary> {
        Some(workspace::SearchSummary {
            badge: SharedString::new_static(RequestKind::Grpc.label()),
            url: self.draft.target.clone().into(),
        })
    }
}

impl Render for GrpcEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab: AnyElement = match self.active_tab {
            METADATA_TAB_INDEX => self.metadata.clone().into_any_element(),
            AUTH_TAB_INDEX => self.auth_tab.clone().into_any_element(),
            SETTINGS_TAB_INDEX => self.render_settings_tab(window, cx),
            _ => self.render_message_tab(cx),
        };
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .key_context(REQUEST_EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::handle_send))
            .on_action(cx.listener(Self::handle_cancel))
            .on_action(cx.listener(Self::handle_focus_url_bar))
            .on_action(cx.listener(Self::handle_save))
            .on_action(cx.listener(Self::handle_send_stream_message))
            .on_action(cx.listener(Self::handle_end_stream))
            .on_action(cx.listener(Self::handle_cancel_stream))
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
                    .child(crate::breadcrumb::breadcrumb_row(
                        None,
                        &self.draft.name,
                        cx.listener(|editor, _event, window, cx| editor.save(window, cx)),
                        None,
                        cx,
                    ))
                    .child(self.render_url_row(cx))
                    .children(self.render_inline_error(cx))
                    .children(render_notice(
                        self.binding.workspace_connect(),
                        cx.listener(|editor, _event, window, cx| {
                            editor.connect_workspace(window, cx)
                        }),
                    ))
                    .child(self.render_schema_row(window, cx))
                    .children(self.render_descriptor_error(cx))
                    .child(
                        div()
                            .border_b_1()
                            .border_color(cx.theme().colors().border_variant)
                            .child(self.tab_bar.clone()),
                    )
                    .child(div().flex_1().min_h_0().min_w_0().child(tab))
                    .into_any_element(),
                if self.shows_stream() {
                    self.render_stream_pane(cx)
                } else {
                    v_flex()
                        .size_full()
                        .min_h_0()
                        .child(self.response_view.clone())
                        .into_any_element()
                },
                cx,
            ))
    }
}

/// A gRPC-Web server stream collected into one response: the messages as a JSON array.
fn collected_stream(stream: grpc_web::GrpcWebStreamResponse) -> GrpcResponse {
    let mut response = stream.response;
    response.message_json = Some(format!("[{}]", stream.messages.join(",\n")));
    response
}

/// A fresh gRPC draft, as `NewGrpcRequest` opens it.
pub(crate) fn fresh_grpc_request() -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from(NEW_REQUEST_NAME),
        target: String::new(),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::<KeyValue>::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: true,
        descriptor_source: DescriptorSource::default(),
        extra: BTreeMap::new(),
    }
}

/// Register `NewGrpcRequest` and the gRPC opener (tree and quick open).
pub fn init(cx: &mut App) {
    grpc_definition::init(cx);
    cx.on_action(open_new_grpc_request);
    register_opener(RequestKind::Grpc, open_grpc, cx);
}

/// `NewGrpcRequest`: a fresh gRPC tab with the cursor in its target field.
fn open_new_grpc_request(_: &NewGrpcRequest, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |_root, window, cx| {
                if let Err(error) = open_grpc(Request::Grpc(fresh_grpc_request()), window, cx) {
                    crate::open_item::show_open_error(&error, window, cx);
                }
            })
            .is_err()
        {
            // The window closed between the keystroke and this callback.
        }
    });
}

/// gRPC's opener: the request's tab in the center pane, or the one already showing it.
fn open_grpc(request: Request, window: &mut Window, cx: &mut App) -> Result<(), OpenItemError> {
    let Request::Grpc(grpc) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let pane = workspace.read(cx).center_pane().clone();
    let open = pane.update(cx, |pane, cx| {
        pane.activate_item_with_persistent_id(&grpc.id.to_string(), cx)
    });
    if let Some(editor) = open.and_then(|view| view.downcast::<GrpcEditor>().ok()) {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
        return Ok(());
    }
    let editor = cx.new(|cx| GrpcEditor::new(grpc, window, cx));
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    Ok(())
}

/// The one key a gRPC tab's saved draft is wrapped under (`session_binding`).
const DRAFT_KEY: &str = "grpc_draft";

/// The item kind `workspace::Restore` rebuilds a saved gRPC tab through: the draft
/// [`workspace::Item::serialize_draft`] stored, under the id it was saved under, with
/// the binding it was saved with. Restored idle: nothing is invoked on relaunch.
pub fn restore_item_kind() -> workspace::ItemFactory {
    Arc::new(
        |item_id: &str, draft: Option<String>, window: &mut Window, cx: &mut App| {
            let (request, binding) =
                session_binding::draft_of::<GrpcRequest>(draft.as_deref()?, DRAFT_KEY)?;
            if request.id.to_string() != item_id {
                return None;
            }
            // Set while the editor is built, so the scope wire's `observe_new` sees it.
            let editor = cx.new(|cx| GrpcEditor {
                binding,
                ..GrpcEditor::new(request, window, cx)
            });
            Some(Box::new(editor))
        },
    )
}

#[cfg(test)]
#[path = "grpc_field_box_tests.rs"]
mod field_box_tests;

#[cfg(test)]
#[path = "grpc_editor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grpc_streaming_vars_tests.rs"]
mod streaming_vars_tests;

#[cfg(test)]
#[path = "grpc_load_timeout_tests.rs"]
mod load_timeout_tests;

#[cfg(test)]
#[path = "grpc_plaintext_flag_tests.rs"]
mod plaintext_flag_tests;

#[cfg(test)]
#[path = "grpc_example_confirm_tests.rs"]
mod example_confirm_tests;

#[cfg(test)]
#[path = "grpc_message_hint_tests.rs"]
mod message_hint_tests;

#[cfg(test)]
#[path = "grpc_invoke_triggers_tests.rs"]
mod invoke_triggers_tests;
