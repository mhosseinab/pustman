//! The GraphQL query editor's schema (PRD REQ-GQL-02, board "SPEC · GraphQL · Fetch
//! schema" 90:1520, restyled by Figma 110:8333): the schema line under the Explorer's
//! header and its Refetch button, the schema cache read on open and written after a
//! fetch, and the schema-aware completion and hover in the query editor.
//!
//! The line reads "{{url}} · N types · fetched <age>" with a green dot, "Fetching
//! schema…", or the failure in the error colour with an alert icon (plus the existing
//! error toast); the Explorer's body offers Retry.
//!
//! Completions and hover come from [`http_engine::graphql_assist`]; the list is the URL
//! bar's [`VariableAutocomplete`] popover over the query's [`TextArea`] with a
//! [`SchemaSource`] — one popover, no copy.
//!
//! `Decision:` the fetch runs under its own [`SendOwner`] — the query area's entity id,
//! unique per tab — and its own task field, so Fetch schema and Send never cancel each
//! other (`introspect` replaces its owner's send in flight).
//!
//! `Decision:` the cache key is the request's URL as written (`{{base}}/graphql`), not
//! as resolved: the editor opens before the scope wire hands it its variables, and a
//! key both the open-time read and the fetch-time write can compute is what makes the
//! cached schema load without the network. The request's secret values — secret
//! variables' local values and the Auth tab's literal credentials — go to
//! [`GraphQlSchemaCacheRepo`](storage::GraphQlSchemaCacheRepo) so none reaches the key.
//!
//! `Decision:` the cache is the app's [`LocalStore`], installed with
//! [`install_schema_store`]; with none installed (a bare test window) a fetch still
//! works and simply caches nothing.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use api_model::{Auth, GraphQlRequest, HttpRequest, SecretValues, VariableKind};
use console::{ConsoleStore, record_error_as, record_outcome_as};
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, ElementId, Global, IntoElement, ParentElement,
    Pixels, Point, Role, SharedString, Task, Window, anchored, deferred,
};
use http_engine::graphql;
use http_engine::graphql::GraphQlSendInput;
use http_engine::graphql_assist::{self, Hover};
use http_engine::graphql_schema::{
    GraphQlSchema, INTROSPECTION_OPERATION, INTROSPECTION_QUERY, Introspection, IntrospectionError,
    RecordedIntrospection, introspect_recorded, parse_introspection,
};
use http_engine::{PipelineError, SendOutcome, SendOwner};
use pustman_actions::graphql::FetchSchema;
use storage::LocalStore;
use time::OffsetDateTime;
use ui::prelude::*;
use variables::ScopeStack;

use crate::graphql_editor::GraphQlEditor;
use crate::graphql_explorer::{SchemaLine, SchemaLineTone};
use crate::send::RequestClient;
use crate::variable_autocomplete::{CompletionInsert, CompletionSource, CompletionTrigger};

/// Test hook: the schema line under the Explorer's header.
pub const SCHEMA_STATUS_SELECTOR: &str = "graphql-schema-status";
/// The toast when the platform has no file dialog to offer.
pub const FILE_DIALOG_UNAVAILABLE: &str = "Couldn't open the file dialog. Your desktop has no \
file chooser service (xdg-desktop-portal); install one, then try again.";
/// Test hook: the Explorer header's Refetch button.
pub const FETCH_SCHEMA_SELECTOR: &str = "graphql-fetch-schema";
/// Test hook: the hover card over the query editor.
pub const SCHEMA_HOVER_SELECTOR: &str = "graphql-schema-hover";

/// The hover card's widest extent, so a long description wraps.
const HOVER_WIDTH_PX: f32 = 320.;

/// The app's local store, where fetched schemas are cached per URL.
pub struct GraphQlSchemaStore(pub Arc<Mutex<LocalStore>>);

impl Global for GraphQlSchemaStore {}

/// Install the store the GraphQL tabs cache their schemas in.
pub fn install_schema_store(store: Arc<Mutex<LocalStore>>, cx: &mut App) {
    cx.set_global(GraphQlSchemaStore(store));
}

/// Where the tab's schema stands.
#[derive(Clone, Debug, PartialEq)]
pub enum SchemaStatus {
    /// No schema fetched or cached for this URL.
    None,
    Fetching,
    Loaded {
        type_count: usize,
        fetched_at: OffsetDateTime,
    },
    /// The last fetch failed; the message is the user-facing reason.
    Failed(SharedString),
}

/// The schema the editor and its completion source share: the source has no `App` to
/// read the editor with, so both hold this cell.
pub(crate) type SharedSchema = Rc<RefCell<Option<Arc<GraphQlSchema>>>>;

/// One tab's schema state.
pub(crate) struct SchemaBar {
    pub(crate) status: SchemaStatus,
    pub(crate) schema: SharedSchema,
    /// The URL (as written) the shown schema was fetched or cached for, and when.
    schema_source: Option<(String, OffsetDateTime)>,
    /// The fetch in flight. Its own slot: a send never replaces it, nor it a send.
    pub(crate) pending_fetch: Option<Task<()>>,
    /// The cache read for the current URL; replacing it drops a stale read.
    pending_cache_load: Option<Task<()>>,
    /// The documentation under the pointer in the query editor, and where to show it.
    pub(crate) hover: Option<(Hover, Point<Pixels>)>,
    /// The query offset the last hover was worked out for: a pointer moving within one
    /// character asks for nothing new, so the query is not copied on every move.
    hover_offset: Option<usize>,
}

impl SchemaBar {
    pub(crate) fn new() -> Self {
        Self {
            status: SchemaStatus::None,
            schema: Rc::new(RefCell::new(None)),
            schema_source: None,
            pending_fetch: None,
            pending_cache_load: None,
            hover: None,
            hover_offset: None,
        }
    }
}

/// The query editor's completion source: the schema's fields, arguments, enum values
/// and types at the caret, from [`graphql_assist::completions`].
pub(crate) struct SchemaSource {
    schema: SharedSchema,
    /// The completions [`CompletionSource::trigger`] found, read back by `items`.
    found: RefCell<Vec<String>>,
}

impl SchemaSource {
    pub(crate) fn new(schema: SharedSchema) -> Self {
        Self {
            schema,
            found: RefCell::new(Vec::new()),
        }
    }
}

impl CompletionSource for SchemaSource {
    fn trigger(&self, text: &str, caret: usize) -> Option<CompletionTrigger> {
        let schema = self.schema.borrow().clone()?;
        let completions = graphql_assist::completions(&schema, text, caret);
        // Opens on a typed name only: an empty prefix would pop the list on every
        // space and newline of the query.
        if completions.replace.is_empty() || completions.items.is_empty() {
            self.found.borrow_mut().clear();
            return None;
        }
        let query = text.get(completions.replace.clone())?.to_string();
        *self.found.borrow_mut() = completions
            .items
            .into_iter()
            .map(|item| item.label)
            .collect();
        Some(CompletionTrigger {
            query,
            replace_range: completions.replace,
        })
    }

    fn items(&self, _query: &str) -> Vec<String> {
        // `graphql_assist` already filtered by the typed name.
        self.found.borrow().clone()
    }

    fn accept_text(&self, item: &str, _text_after: &str) -> CompletionInsert {
        CompletionInsert {
            text: item.to_string(),
            consumed_after: 0,
        }
    }

    fn list_label(&self) -> SharedString {
        SharedString::new_static("Schema completions")
    }
}

/// The request's secret values: secret variables' local values and the Auth tab's
/// literal credentials — what must never reach the cache key.
fn request_secrets(editor: &GraphQlEditor) -> SecretValues {
    let mut values: Vec<String> = Vec::new();
    for scope in editor.scopes().scopes() {
        for variable in &scope.variables {
            if variable.kind == VariableKind::Secret
                && let Some(value) = editor.scopes().local_value(&variable.key)
            {
                values.push(value.to_string());
            }
        }
    }
    let literal = match &editor.draft().auth {
        Auth::Basic { password, .. } => password.clone(),
        Auth::Bearer { token, .. } => token.clone(),
        Auth::ApiKey { value, .. } => value.clone(),
        _ => None,
    };
    values.extend(literal);
    SecretValues::from_values(values)
}

/// Put a schema fetch in the Console like any send (redacted there): the exchange when
/// the server answered, else the send's failure. Without a Console nothing is recorded.
fn record_fetch(
    outcome: Option<&SendOutcome>,
    result: &Result<Introspection, IntrospectionError>,
    request: Option<&HttpRequest>,
    cx: &mut App,
) {
    if cx.try_global::<ConsoleStore>().is_none() {
        return;
    }
    match (outcome, result) {
        (Some(outcome), _) => record_outcome_as(graphql::PROTOCOL, outcome, cx),
        (None, Err(IntrospectionError::Send(error))) => {
            record_error_as(graphql::PROTOCOL, request, error, cx)
        }
        (None, _) => {}
    }
}

/// The cache's view of a request: its URL with every non-secret `{{variable}}` filled
/// in ([`cache_url`]) and its secret values, or `None` when a secret is too short to
/// mask — then the key could carry it, so nothing is cached or read for this request.
pub(crate) fn cache_key_parts(editor: &GraphQlEditor) -> Option<(String, SecretValues)> {
    let url = cache_url(&editor.draft().url, editor.scopes());
    let secrets = request_secrets(editor);
    if url.trim().is_empty() || secrets.refused_count() > 0 {
        return None;
    }
    Some((url, secrets))
}

/// `url` with each placeholder bound to a non-secret variable replaced by its value, so
/// `{{base}}/graphql` keys one entry per environment. A secret, dynamic or unbound
/// placeholder stays as written: the key is the same whether or not a secret's value
/// has loaded yet, and never holds one.
pub(crate) fn cache_url(url: &str, scopes: &ScopeStack) -> String {
    let mut keyed = String::with_capacity(url.len());
    let mut cursor = 0;
    for span in variables::spans(url, scopes) {
        let value = scopes
            .find(&span.name)
            .filter(|binding| binding.variable.kind == VariableKind::Default)
            .and_then(|binding| binding.value);
        if let Some(value) = value {
            keyed.push_str(url.get(cursor..span.range.start).unwrap_or(""));
            keyed.push_str(value);
            cursor = span.range.end;
        }
    }
    keyed.push_str(url.get(cursor..).unwrap_or(""));
    keyed
}

/// "just now", "2 min ago", "3 h ago", "4 d ago".
pub fn fetched_age(fetched_at: OffsetDateTime, now: OffsetDateTime) -> String {
    let minutes = (now - fetched_at).whole_minutes().max(0);
    match minutes {
        0 => String::from("just now"),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        _ => format!("{} d ago", minutes / 1440),
    }
}

/// Where the schema line says the schema came from: the URL's leading
/// `{{variable}}` or its host, `{{shop_url}}` for `{{shop_url}}/api/graphql.json`.
pub fn schema_source_label(url: &str) -> String {
    let url = url.trim();
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .filter(|host| !host.is_empty())
        .unwrap_or("this URL")
        .to_string()
}

/// `1897` as "1,897".
fn group_thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// What a failed fetch says inline, after "Schema fetch failed: ".
fn failure_reason(error: &IntrospectionError) -> String {
    match error {
        IntrospectionError::Send(PipelineError::Transport(error)) => error.user_message(),
        other => other.to_string(),
    }
}

impl GraphQlEditor {
    /// The schema's status, as the Query heading shows it.
    pub fn schema_status(&self) -> &SchemaStatus {
        &self.schema_bar.status
    }

    /// The loaded schema, if any.
    pub fn schema(&self) -> Option<Arc<GraphQlSchema>> {
        self.schema_bar.schema.borrow().clone()
    }

    /// Whether a schema fetch is in flight.
    pub fn is_fetching_schema(&self) -> bool {
        self.schema_bar.pending_fetch.is_some()
    }

    /// The hover documentation showing over the query editor.
    pub fn schema_hover(&self) -> Option<&Hover> {
        self.schema_bar.hover.as_ref().map(|(hover, _)| hover)
    }

    pub(crate) fn handle_fetch_schema(
        &mut self,
        _: &FetchSchema,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fetch_schema(window, cx);
    }

    /// Fetch the schema by introspection, under this tab's own schema owner, then
    /// cache it. A failure shows inline, and as a toast only while the Explorer that
    /// shows it inline is folded away.
    pub fn fetch_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.schema_bar.pending_fetch.is_some() {
            return;
        }
        let window_handle = window.window_handle();
        let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        else {
            self.fail_schema_fetch(
                String::from("Pustman's HTTP client is not available."),
                window_handle,
                cx,
            );
            return;
        };
        let input = GraphQlSendInput {
            request: self.draft().clone(),
            ancestors: self.auth_ancestors(cx),
            scopes: self.scopes().clone(),
            secrets: self.secret_sources().store.clone(),
            secret_key: self.secret_sources().key_of.clone(),
        };
        let cache_key = cache_key_parts(self);
        let fetched_url = self.draft().url.clone();
        let owner = SendOwner::from(self.query_input().entity_id());
        let installation_key = self.installation_key().map(str::to_string);
        // What a failed send's Console entry shows: the introspection request as built.
        let console_request = graphql::to_http_request(&GraphQlRequest {
            query: INTROSPECTION_QUERY.to_string(),
            variables: String::new(),
            operation_name: Some(INTROSPECTION_OPERATION.to_string()),
            ..self.draft().clone()
        })
        .ok();
        let fetch = client.update(cx, |client, cx| {
            introspect_recorded(client, owner, input, installation_key, cx)
        });
        let store = cx
            .try_global::<GraphQlSchemaStore>()
            .map(|store| store.0.clone());
        self.schema_bar.status = SchemaStatus::Fetching;
        self.schema_bar.hover = None;
        self.schema_bar.hover_offset = None;
        self.schema_bar.pending_fetch = Some(cx.spawn(async move |this, cx| {
            let RecordedIntrospection { outcome, result } = fetch.await;
            let fetched_at = OffsetDateTime::now_utc();
            let mut cache_error = None;
            if let (Ok(introspection), Some(store), Some((url, secrets))) =
                (&result, store, cache_key)
            {
                let raw = String::from_utf8_lossy(&introspection.raw).into_owned();
                let write = cx
                    .background_spawn(async move {
                        let store = store
                            .lock()
                            .map_err(|_| String::from("the local store is unavailable"))?;
                        store
                            .graphql_schemas()
                            .put(&url, &secrets, &raw, fetched_at)
                            .map_err(|error| error.to_string())
                    })
                    .await;
                cache_error = write.err();
            }
            this.update(cx, |editor, cx| {
                editor.schema_bar.pending_fetch = None;
                record_fetch(outcome.as_ref(), &result, console_request.as_ref(), cx);
                if let Some(error) = &cache_error {
                    crate::save::show_toast(
                        window_handle,
                        format!("Schema not saved: {error}"),
                        Severity::Warning,
                        cx,
                    );
                }
                // The URL changed while the fetch ran: its answer is the old URL's
                // (cached under that URL above), never shown for the new one.
                if editor.draft().url != fetched_url {
                    editor.show_current_schema(cx);
                    editor.load_cached_schema(cx);
                    return;
                }
                match result {
                    Ok(introspection) => {
                        editor.set_schema(introspection.schema, fetched_url, fetched_at, cx);
                    }
                    Err(error) => {
                        editor.fail_schema_fetch(failure_reason(&error), window_handle, cx)
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Ask for an introspection result saved as JSON and show it as this URL's schema
    /// ("Load from file…" after a failed fetch). A file that cannot be read or is not
    /// an introspection result says why in a toast; the schema shown before stays.
    pub fn load_schema_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::new_static("Load schema")),
        });
        let url = self.draft().url.clone();
        cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => path,
                    None => return,
                },
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    // The platform's reason (a D-Bus error without a file-chooser
                    // portal) means nothing to the user; it goes to the log.
                    log::warn!("schema file dialog failed: {error:#}");
                    cx.update(|cx| {
                        crate::save::show_toast(
                            window_handle,
                            String::from(FILE_DIALOG_UNAVAILABLE),
                            Severity::Error,
                            cx,
                        )
                    });
                    return;
                }
            };
            let parsed = cx
                .background_spawn(async move {
                    let bytes = std::fs::read(&path)
                        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                    parse_introspection(&bytes).map_err(|error| {
                        format!("{} is not an introspection result: {error}", path.display())
                    })
                })
                .await;
            this.update(cx, |editor, cx| match parsed {
                Ok(schema) => editor.set_schema(schema, url, OffsetDateTime::now_utc(), cx),
                Err(message) => {
                    crate::save::show_toast(window_handle, message, Severity::Error, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn fail_schema_fetch(
        &mut self,
        reason: String,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let message = format!("Schema fetch failed: {reason}");
        self.schema_bar.status = SchemaStatus::Failed(SharedString::from(message.clone()));
        if self.explorer.read(cx).is_collapsed() {
            crate::save::show_toast(window_handle, message, Severity::Error, cx);
        }
        cx.notify();
    }

    fn set_schema(
        &mut self,
        schema: GraphQlSchema,
        url: String,
        fetched_at: OffsetDateTime,
        cx: &mut Context<Self>,
    ) {
        *self.schema_bar.schema.borrow_mut() = Some(Arc::new(schema));
        self.schema_bar.schema_source = Some((url, fetched_at));
        self.show_current_schema(cx);
        self.schedule_validation(cx);
    }

    /// Stop the schema fetch in flight; the schema shown before it stays.
    pub fn cancel_schema_fetch(&mut self, cx: &mut Context<Self>) {
        if self.schema_bar.pending_fetch.take().is_none() {
            return;
        }
        if let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        {
            let owner = SendOwner::from(self.query_input().entity_id());
            client.update(cx, |client, cx| client.cancel_as(owner, cx));
        }
        self.show_current_schema(cx);
    }

    /// The status of the schema already shown: loaded, or none.
    fn show_current_schema(&mut self, cx: &mut Context<Self>) {
        let type_count = self
            .schema_bar
            .schema
            .borrow()
            .as_ref()
            .map(|schema| schema.types.len());
        self.schema_bar.status = match (type_count, &self.schema_bar.schema_source) {
            (Some(type_count), Some((_, fetched_at))) => SchemaStatus::Loaded {
                type_count,
                fetched_at: *fetched_at,
            },
            _ => SchemaStatus::None,
        };
        cx.notify();
    }

    /// Whether the shown schema belongs to a URL other than the one in the URL bar.
    pub fn schema_is_for_another_url(&self) -> bool {
        self.schema_bar
            .schema_source
            .as_ref()
            .is_some_and(|(url, _)| *url != self.draft().url)
    }

    /// Read the cached schema for the current URL, off the foreground. A fetch in
    /// flight wins: its answer is newer than anything cached.
    pub(crate) fn load_cached_schema(&mut self, cx: &mut Context<Self>) {
        if self.schema_bar.pending_fetch.is_some() {
            return;
        }
        // A miss keeps whatever schema is shown (the status says when it is another
        // URL's); only a hit replaces it.
        cx.notify();
        let Some(store) = cx
            .try_global::<GraphQlSchemaStore>()
            .map(|store| store.0.clone())
        else {
            self.schema_bar.pending_cache_load = None;
            return;
        };
        let Some((key_url, secrets)) = cache_key_parts(self) else {
            self.schema_bar.pending_cache_load = None;
            return;
        };
        let url = self.draft().url.clone();
        let read = cx.background_spawn(async move {
            let store = store.lock().ok()?;
            let cached = store
                .graphql_schemas()
                .get(&key_url, &secrets)
                .map_err(|error| log::warn!("the cached GraphQL schema is unreadable: {error}"))
                .ok()??;
            let schema = http_engine::graphql_schema::parse_introspection(
                cached.introspection_json.as_bytes(),
            )
            .map_err(|error| log::warn!("the cached GraphQL schema does not parse: {error}"))
            .ok()?;
            Some((schema, url, key_url, cached.fetched_at))
        });
        self.schema_bar.pending_cache_load = Some(cx.spawn(async move |this, cx| {
            let Some((schema, url, key_url, fetched_at)) = read.await else {
                return;
            };
            this.update(cx, |editor, cx| {
                editor.schema_bar.pending_cache_load = None;
                // The URL, or the environment it resolves in, may have changed meanwhile.
                let current =
                    editor.draft().url == url && cache_url(&url, editor.scopes()) == key_url;
                if editor.schema_bar.pending_fetch.is_none() && current {
                    editor.schema_bar.hover = None;
                    editor.schema_bar.hover_offset = None;
                    editor.set_schema(schema, url, fetched_at, cx);
                }
            })
            .ok();
        }));
    }

    /// The pointer moved over the query editor: show the documentation of the name
    /// under it, if the schema knows it.
    pub(crate) fn hover_query_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let offset = self.query_input().read(cx).offset_for_point(position);
        if offset.is_some() && offset == self.schema_bar.hover_offset {
            return;
        }
        self.schema_bar.hover_offset = offset;
        let hover = self.schema().and_then(|schema| {
            let area = self.query_input().read(cx);
            graphql_assist::hover(&schema, &area.text(), offset?)
        });
        let changed = match (&self.schema_bar.hover, &hover) {
            (Some((shown, _)), Some(next)) => shown != next,
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.schema_bar.hover = hover.map(|hover| (hover, position));
            cx.notify();
        }
    }

    pub(crate) fn clear_query_hover(&mut self, cx: &mut Context<Self>) {
        self.schema_bar.hover_offset = None;
        if self.schema_bar.hover.take().is_some() {
            cx.notify();
        }
    }

    /// The status text and button at the right of the Query heading.
    /// The Explorer's schema line for the current status (Figma 110:8333): where the
    /// schema came from, its size and age; "Fetching schema…"; or the failure.
    pub(crate) fn schema_line(&self) -> SchemaLine {
        let source = schema_source_label(&self.draft().url);
        let (text, tone) = match &self.schema_bar.status {
            SchemaStatus::None => (format!("{source} · no schema yet"), SchemaLineTone::Idle),
            SchemaStatus::Fetching => (String::from("Fetching schema…"), SchemaLineTone::Idle),
            SchemaStatus::Loaded { type_count, .. } if self.schema_is_for_another_url() => (
                format!("{type_count} types · from a different URL"),
                SchemaLineTone::Idle,
            ),
            SchemaStatus::Loaded {
                type_count,
                fetched_at,
            } => (
                format!(
                    "{source} · {} types · fetched {}",
                    group_thousands(*type_count),
                    fetched_age(*fetched_at, OffsetDateTime::now_utc())
                ),
                SchemaLineTone::Ready,
            ),
            SchemaStatus::Failed(message) => (
                message
                    .strip_prefix("Schema fetch failed: ")
                    .map(|reason| format!("Schema fetch failed · {reason}"))
                    .unwrap_or_else(|| message.to_string()),
                SchemaLineTone::Failed,
            ),
        };
        SchemaLine {
            text: SharedString::from(text),
            tone,
        }
    }

    /// The hover card over the query editor, at the pointer.
    pub(crate) fn render_schema_hover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (hover, position) = self.schema_bar.hover.as_ref()?;
        let mut lines = hover.contents.splitn(2, '\n');
        let signature = SharedString::from(lines.next().unwrap_or_default().to_string());
        let description = lines
            .next()
            .map(|text| SharedString::from(text.trim().to_string()))
            .filter(|text| !text.is_empty());
        let card = v_flex()
            .id(ElementId::Name(SharedString::new_static(
                SCHEMA_HOVER_SELECTOR,
            )))
            .debug_selector(|| SCHEMA_HOVER_SELECTOR.to_string())
            .role(Role::Tooltip)
            .aria_label(SharedString::from(hover.contents.clone()))
            .elevation_2(cx)
            .rounded_sm()
            .max_w(px_to_rems(HOVER_WIDTH_PX))
            .px(DynamicSpacing::Base06.rems(cx))
            .py(DynamicSpacing::Base04.rems(cx))
            .gap(DynamicSpacing::Base02.rems(cx))
            .child(Label::new(signature).size(LabelSize::Small).content_font())
            .children(
                description
                    .map(|text| Label::new(text).size(LabelSize::XSmall).color(Color::Muted)),
            );
        Some(
            deferred(
                anchored()
                    .position(*position + gpui::point(Pixels::ZERO, DynamicSpacing::Base16.px(cx)))
                    .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                    .child(card),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
#[path = "graphql_schema_bar_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_schema_bar_hover_edit_tests.rs"]
mod hover_edit_tests;

#[cfg(test)]
#[path = "graphql_schema_bar_cache_key_tests.rs"]
mod cache_key_tests;

#[cfg(test)]
#[path = "graphql_schema_bar_console_tests.rs"]
mod console_tests;

#[cfg(test)]
#[path = "graphql_schema_bar_cache_url_tests.rs"]
mod cache_url_tests;
