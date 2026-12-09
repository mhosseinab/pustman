//! The GraphQL request tab (PRD REQ-GQL-01): a [`GraphQlEditor`] item holding a
//! [`GraphQlRequest`] draft. It reuses the HTTP editor's pieces — the [`UrlBar`]'s URL
//! field (with its `{{variable}}` autocomplete and hover), the [`Headers`] table and the
//! [`AuthTab`] — and adds the query and variables editors, the variables' inline JSON
//! error (line and column, from [`graphql::to_http_request`]'s
//! [`GraphQlError::InvalidVariables`]) and an operation picker that shows only when the
//! document names several operations ([`graphql::operation_names`]).
//!
//! Send goes through [`HttpClient::send_graphql`] on the app's [`RequestClient`], so the
//! wire, history row, secrets and cancellation are the HTTP pipeline's own; the result
//! lands in the embedded [`ResponseView`] under [`graphql::PROTOCOL`] (its errors panel)
//! and the Console entry is recorded here as the caller's, like every send.
//! `workspace::Save` writes a `.graphql.json` item through [`workspace_store::save_item`].
//!
//! `Decision:` the URL row shows a fixed "POST" label and the [`UrlBar`]'s URL field
//! only — its hover entity, which hosts the input, autocomplete and hover — not the
//! method picker: a GraphQL request is always sent as `POST` (`graphql::to_http_request`),
//! so a picker would offer choices the send ignores.
//!
//! `Decision:` the shared tabs are built from [`http_shape`], the request as the HTTP
//! pipeline sees it minus the body text: they read URL, headers, auth and settings, and
//! the raw JSON body mode makes the Headers tab list the `Content-Type: application/json`
//! the send adds.
//!
//! The request and response sit in `response_split`'s shared resizable split, and the
//! Query and Variables editors in a resizable column split; both fractions are
//! the app-wide [`workspace::PaneSplits`].
//!
//! The pre-send unresolved-variable check and its bar are the HTTP editor's own
//! (`unresolved_warning`'s `drop_keychain_resolved` and `unresolved_bar`), run on the
//! request as it goes on the wire (REQ-VAR-07). `workspace::Save` reaches this tab
//! through `save`'s app-level handler and its one-write-at-a-time cycle.
//!
//! The app's scope wire binds this tab like the HTTP editor — scopes, secret
//! sources and [`GraphQlEditor::bind_installation_key`], the HTTP editor's own binding —
//! and the Auth tab's "Get new access token" and "Clear token" run through the HTTP
//! editor's handler (`oauth2_form::run_oauth2_token_request`) with this tab's request.
//! [`restore_item_kind`] rebuilds an open GraphQL tab on relaunch.
//!
//! Each Query-tab editor's hint is its `TextArea` placeholder: board 25:491 draws only a
//! title above each box, and the guidance must survive for an empty editor.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use api_model::{Auth, Body, GraphQlRequest, HttpRequest, ItemId, Method, RawLanguage, Request};
use console::{ConsoleStore, record_error_as, record_outcome_as, record_warnings_as};
use gpui::Role;
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, SharedString, Subscription, Task, Window,
};
use http_engine::graphql::{self, GraphQlError, GraphQlSendInput};
use http_engine::{
    PipelineError, SendInput, SendOutcome, SendOwner, TransportError, Warning, presend_warnings,
};
use pustman_actions::request::{Cancel, FocusUrlBar, Send};
use pustman_actions::workspace::NewGraphQlRequest;
use response_viewer::ResponseView;
use secrets::SecretStore;
use text_input::{TextArea, TextInputEvent};
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack};
use workspace::{ItemFactory, Workspace};

use crate::auth_tab::{AuthTab, AuthTabEvent};
use crate::graphql_diagnostics::QueryDiagnostics;
use crate::graphql_explorer::{ExplorerEvent, ExplorerState, GraphQlExplorer};
use crate::graphql_format;
use crate::graphql_schema_bar::{SchemaBar, SchemaSource};
use crate::headers::{Headers, HeadersEvent};
use crate::oauth2_form::{self, OAuth2TokenHost};
use crate::open_item::{OpenItemError, RequestKind, register_opener};
use crate::response_split::SPLIT_HANDLE_SELECTOR;
use crate::restore_binding;
use crate::save::{SavesToFile, file_in, save_tab, window_root};
use crate::send::{InlineError, RequestClient};
use crate::settings_tab::{SettingsTab, SettingsTabEvent};
use crate::unresolved_warning::{
    UnresolvedWarning, drop_keychain_resolved, unresolved_bar, unresolved_names,
};
use crate::url_bar::{UrlBar, UrlBarEvent};
use crate::variable_autocomplete::{CompletionTarget, VariableAutocomplete};
use crate::variable_highlight;
use crate::variable_line::{LineInputs, VariableLine, VariableLineEntry, VariableLineHost};
use crate::workspace_connect::{KeptUnbound, WorkspaceConnect, render_notice};
use crate::{HistoryOrigin, OpenedFromHistory, REQUEST_EDITOR_CONTEXT, SecretSources};
use response_viewer::pretty::Formatter;
use workspace::pane_splits::GraphQlSplit;

/// Test hook: the Docs column's hint while nothing is selected.
pub const DOCS_PLACEHOLDER_SELECTOR: &str = "graphql-docs-placeholder";

/// Test hook: the operation picker over the query editor.
pub const OPERATION_PICKER_SELECTOR: &str = "graphql-operation-picker";

/// Test hook: the operation picker's trigger button.
pub const OPERATION_TRIGGER_SELECTOR: &str = "graphql-operation-trigger";

/// Test hook: the variables' JSON error under the variables editor.
pub const VARIABLES_ERROR_SELECTOR: &str = "graphql-variables-error";

/// Test hook: the handle between the Query and Variables editors.
pub(crate) const COLUMNS_HANDLE_SELECTOR: &str = "graphql-columns-handle";
/// Test hook: the query editor's Beautify button.
pub const QUERY_BEAUTIFY_SELECTOR: &str = "graphql-query-beautify";
/// Test hook: the variables editor's Beautify button.
pub const VARIABLES_BEAUTIFY_SELECTOR: &str = "graphql-variables-beautify";
/// Test hook: why the query's Beautify left it as it was.
pub const QUERY_BEAUTIFY_ERROR_SELECTOR: &str = "graphql-query-beautify-error";
/// Test hook: why the variables' Beautify left them as they were.
pub const VARIABLES_BEAUTIFY_ERROR_SELECTOR: &str = "graphql-variables-beautify-error";

/// Test hook: the inline send failure under the URL row.
pub const GRAPHQL_INLINE_ERROR_SELECTOR: &str = "graphql-inline-error";

/// The tab strip's tabs, in order: Query | Headers | Auth | Settings (Figma 110:8333).
const QUERY_TAB_INDEX: usize = 0;
const HEADERS_TAB_INDEX: usize = 1;
const AUTH_TAB_INDEX: usize = 2;
const SETTINGS_TAB_INDEX: usize = 3;

gpui::actions!(
    graphql_variables,
    [
        /// Opens or folds the GraphQL tab's Variables section.
        ToggleVariables,
    ]
);

/// The height of the operation picker's trigger, the offset its menu drops below it.
const PICKER_HEIGHT_PX: f32 = 28.;

/// The name a new GraphQL tab is born with.
const NEW_REQUEST_NAME: &str = "Untitled GraphQL Request";

/// One open GraphQL request.
pub struct GraphQlEditor {
    focus_handle: FocusHandle,
    draft: GraphQlRequest,
    /// The request as of the last save: the dirty dot compares against it.
    saved: GraphQlRequest,
    url_bar: Entity<UrlBar>,
    headers: Entity<Headers>,
    auth_tab: Entity<AuthTab>,
    /// The HTTP editor's Settings tab, over this request's settings.
    settings_tab: Entity<SettingsTab>,
    pub(crate) query_input: Entity<TextArea>,
    pub(crate) variables_input: Entity<TextArea>,
    tab_bar: Entity<TabBar>,
    active_tab: usize,
    /// The named operations in the query, recomputed on every query edit.
    operation_names: Vec<String>,
    operation_menu: Option<Entity<ContextMenu>>,
    _operation_menu_subscription: Option<Subscription>,
    operation_focus: FocusHandle,
    /// Why the variables are not JSON, recomputed on every variables edit.
    variables_error: Option<GraphQlError>,
    /// How many top-level variables the JSON defines, for the section's badge.
    variables_count: Option<usize>,
    /// Why the last Beautify of the query left it as it was; cleared by its next edit.
    query_beautify_error: Option<SharedString>,
    /// Why the last Beautify of the variables left them as they were.
    variables_beautify_error: Option<SharedString>,
    /// Why the last send failed, shown under the URL row.
    inline_error: Option<InlineError>,
    /// The send in flight; replacing or dropping it cancels the request.
    pending_send: Option<Task<()>>,
    /// The subscription session when the operation is a `subscription` (`graphql_subscription`).
    subscription: graphql_subscription::SubscriptionSession,
    /// The schema behind the query editor and its fetch (`graphql_schema_bar`).
    pub(crate) schema_bar: SchemaBar,
    /// The schema tree left of the query editor (`graphql_explorer`).
    pub(crate) explorer: Entity<GraphQlExplorer>,
    /// The checkbox query builder's state (`graphql_builder_view`).
    pub(crate) builder: crate::graphql_builder_view::BuilderSync,
    /// Whether the query editor has ever held focus; until it has, an Explorer insert
    /// lands inside the first selection set rather than at offset 0.
    query_caret_placed: bool,
    /// The query's cached validation errors (`graphql_diagnostics`).
    pub(crate) diagnostics: QueryDiagnostics,
    /// The query editor wrapped in the schema completion popover.
    query_completion: Entity<VariableAutocomplete>,
    /// The pre-send unresolved-variable bar's state (REQ-VAR-07), shared with the HTTP
    /// editor (`unresolved_warning`).
    unresolved_warning: Option<UnresolvedWarning>,
    response_view: Entity<ResponseView>,
    scopes: Arc<ScopeStack>,
    /// Each `{{variable}}` the tab uses and what it resolves to (`variable_line`).
    variable_line: VariableLine,
    secret_sources: SecretSources,
    installation_key: Option<String>,
    /// The installation key of the workspace this tab comes back bound to after a
    /// restart (`restore_binding`), as on the HTTP editor.
    restore_binding: Option<String>,
    /// What the open workspace means for this tab while the wire leaves it unbound
    /// (`workspace_connect`), as on the HTTP editor.
    workspace_connect: WorkspaceConnect,
    /// Why the wire keeps this tab unbound, once it does (`workspace_connect`).
    kept_unbound: Option<KeptUnbound>,
    /// Where this tab came from when History opened it ([`GraphQlEditor::from_history`]);
    /// `None` for every other tab — the HTTP editor's own field.
    history_origin: Option<HistoryOrigin>,
    /// Whether History opened this tab ([`Self::is_from_history`]).
    opened_from_history: bool,
    /// The collection and folder names over this request in the open workspace, `None`
    /// while it has no file there (`breadcrumb`'s wiring keeps it current).
    pub(crate) location: Option<Vec<String>>,
    /// The folder this tab's window had open at its last save (`save::file_in`).
    save_root: Option<PathBuf>,
    /// The folder this request had a file in — one it was read from, or saved to. Only
    /// a tab that had a file in its window's folder can lose it there.
    pub(crate) had_file_in: Option<PathBuf>,
    /// The request's file went away (deleted on disk or in the tree): saves refuse and
    /// say so, so nothing writes the deleted file back as an orphan (#308's rule).
    pub(crate) file_gone: bool,
    /// The request/response split handle's focus target (`response_split`).
    split_focus: FocusHandle,
    /// The Query|Variables column handle's focus target.
    columns_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// The HTTP request the shared URL, Headers and Auth pieces are built from: the GraphQL
/// request as the pipeline sends it — `POST` with a raw JSON body — minus the body text,
/// which the GraphQL editors own.
fn http_shape(request: &GraphQlRequest) -> HttpRequest {
    HttpRequest {
        id: request.id,
        name: request.name.clone(),
        method: Method::Post,
        url: request.url.clone(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: request.headers.clone(),
        body: Body::Raw {
            language: RawLanguage::Json,
            text: String::new(),
            extra: BTreeMap::new(),
        },
        auth: request.auth.clone(),
        settings: request.settings.clone(),
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// The variables' JSON error, if they have one — `to_http_request`'s own check.
fn variables_error_of(request: &GraphQlRequest) -> Option<GraphQlError> {
    graphql::to_http_request(request).err()
}

impl GraphQlEditor {
    /// An editor for `request`; it starts clean.
    pub fn new(mut request: GraphQlRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A request the registry has a file for in this window's folder was read from it.
        let had_file_in =
            file_in(&request.id, window_root(window, cx).as_deref(), cx).map(|file| file.root);
        let operation_names = graphql::operation_names(&request.query);
        // Several operations need a name to run; until one is chosen the first is, and
        // the tab still opens clean (the choice is the default, not an edit).
        if operation_names.len() > 1 && request.operation_name.is_none() {
            request.operation_name = operation_names.first().cloned();
        }
        let shape = http_shape(&request);
        let url_bar = cx.new(|cx| UrlBar::new(Method::Post, request.url.clone(), window, cx));
        let headers = cx.new(|cx| Headers::new(&shape, window, cx));
        let auth_tab = cx.new(|cx| AuthTab::new(&shape, window, cx));
        let settings_tab = cx.new(|cx| SettingsTab::new(&shape, window, cx));
        let query_input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_line_numbers(true)
                .with_content_font()
                .with_placeholder(QUERY_HINT)
                .with_host_empty_state()
                .without_focus_ring()
        });
        query_input.update(cx, |area, cx| area.set_text(&request.query, cx));
        query_input.read(cx).focus_handle(cx).tab_stop(true);
        let variables_input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_line_numbers(true)
                .with_content_font()
                .with_placeholder(VARIABLES_HINT)
        });
        variables_input.update(cx, |area, cx| area.set_text(&request.variables, cx));
        variables_input.read(cx).focus_handle(cx).tab_stop(true);
        let schema_bar = SchemaBar::new();
        let query_completion = cx.new(|cx| {
            VariableAutocomplete::with_source(
                CompletionTarget::Area(query_input.clone()),
                Box::new(SchemaSource::new(schema_bar.schema.clone())),
                window,
                cx,
            )
        });
        let tab_bar = cx.new(|cx| {
            TabBar::new(cx).section().with_tabs(vec![
                Tab::new(
                    SharedString::new_static("graphql-tab-query"),
                    SharedString::new_static("Query"),
                ),
                Tab::new(
                    SharedString::new_static("graphql-tab-headers"),
                    SharedString::new_static("Headers"),
                ),
                Tab::new(
                    SharedString::new_static("graphql-tab-auth"),
                    SharedString::new_static("Auth"),
                ),
                Tab::new(
                    SharedString::new_static("graphql-tab-settings"),
                    SharedString::new_static("Settings"),
                ),
            ])
        });
        let explorer = cx.new(|cx| GraphQlExplorer::new(window, cx));
        let send_owner = SendOwner::from(cx.entity_id());
        let subscriptions = vec![
            cx.subscribe_in(&url_bar, window, Self::on_url_bar_event),
            cx.subscribe_in(&headers, window, Self::on_headers_event),
            cx.subscribe_in(&auth_tab, window, Self::on_auth_tab_event),
            cx.subscribe_in(&settings_tab, window, Self::on_settings_tab_event),
            cx.subscribe_in(&query_input, window, Self::on_query_event),
            cx.subscribe_in(&variables_input, window, Self::on_variables_event),
            cx.subscribe_in(&tab_bar, window, Self::on_tab_bar_event),
            cx.subscribe_in(&explorer, window, Self::on_explorer_event),
            cx.on_focus(
                &query_input.read(cx).focus_handle(cx),
                window,
                |editor, _window, _cx| editor.query_caret_placed = true,
            ),
            // The schema bar notifies on every schema change; the Explorer follows it.
            cx.observe_self(|editor, cx| editor.sync_explorer(cx)),
            cx.on_release(move |editor, cx| editor.cancel_on_release(send_owner, cx)),
            cx.on_release(|editor, cx| editor.end_subscription_on_release(cx)),
            cx.observe_global::<workspace::PaneSplits>(|_editor, cx| cx.notify()),
            cx.observe_global::<GraphQlSplit>(|_editor, cx| cx.notify()),
            // The app installs the store after its startup restore opens tabs.
            cx.observe_global::<crate::graphql_schema_bar::GraphQlSchemaStore>(|editor, cx| {
                editor.load_cached_schema(cx)
            }),
            cx.observe_global::<theme::ThemeStore>(|editor, cx| {
                editor.follow_theme_for_underlines(cx)
            }),
        ];
        let subscription = graphql_subscription::SubscriptionSession::new(&request, window, cx);
        let mut editor = Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            operation_names,
            variables_error: variables_error_of(&request),
            variables_count: variables_count_of(&request.variables),
            query_beautify_error: None,
            variables_beautify_error: None,
            saved: request.clone(),
            draft: request,
            url_bar,
            headers,
            auth_tab,
            settings_tab,
            query_input,
            variables_input,
            tab_bar,
            active_tab: QUERY_TAB_INDEX,
            operation_menu: None,
            _operation_menu_subscription: None,
            operation_focus: cx.focus_handle().tab_stop(true),
            inline_error: None,
            pending_send: None,
            subscription,
            schema_bar,
            explorer,
            builder: Default::default(),
            query_caret_placed: false,
            diagnostics: QueryDiagnostics::default(),
            query_completion,
            unresolved_warning: None,
            response_view: cx.new(ResponseView::new),
            scopes: Arc::new(ScopeStack::new()),
            variable_line: VariableLine::default(),
            secret_sources: SecretSources::default(),
            installation_key: None,
            restore_binding: None,
            workspace_connect: WorkspaceConnect::None,
            kept_unbound: None,
            history_origin: None,
            opened_from_history: false,
            location: None,
            save_root: None,
            had_file_in,
            file_gone: false,
            split_focus: cx.focus_handle().tab_stop(true),
            columns_focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        };
        editor.refresh_highlights(cx);
        let request_id = editor.draft.id;
        editor
            .explorer
            .update(cx, |explorer, cx| explorer.set_request(request_id, cx));
        editor.load_cached_schema(cx);
        editor.sync_explorer(cx);
        editor.refresh_builder_now(cx);
        editor
    }

    /// A tab opened from a History row of a GraphQL send: `request` under a fresh
    /// id, remembering `origin`, the folder and request id it was recorded under — the
    /// same History binding as [`crate::RequestEditor::from_history`]
    /// ([`OpenedFromHistory`]), set while the editor is built so the scope wire's
    /// `observe_new` sees it.
    pub fn from_history(
        request: GraphQlRequest,
        origin: HistoryOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::opened_from_history(request, OpenedFromHistory::new(Some(origin)), window, cx)
    }

    /// A tab opened from a GraphQL History row that recorded no folder: never bound and
    /// asked before it connects, as [`crate::RequestEditor::from_unkeyed_history`].
    pub fn from_unkeyed_history(
        request: GraphQlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::opened_from_history(request, OpenedFromHistory::new(None), window, cx)
    }

    fn opened_from_history(
        request: GraphQlRequest,
        opened: OpenedFromHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            history_origin: opened.origin,
            kept_unbound: opened.kept_unbound,
            opened_from_history: true,
            ..Self::new(request, window, cx)
        }
    }

    /// Where a tab opened from History was recorded; `None` for any other tab.
    pub fn history_origin(&self) -> Option<&HistoryOrigin> {
        self.history_origin.as_ref()
    }

    /// Whether History opened this tab in this session, keyed or not, as
    /// [`crate::RequestEditor::is_from_history`].
    pub fn is_from_history(&self) -> bool {
        self.opened_from_history
    }

    /// The request this tab is editing.
    pub fn draft(&self) -> &GraphQlRequest {
        &self.draft
    }

    /// The query editor.
    pub fn query_input(&self) -> &Entity<TextArea> {
        &self.query_input
    }

    /// The variables editor.
    pub fn variables_input(&self) -> &Entity<TextArea> {
        &self.variables_input
    }

    /// The URL bar whose URL field this tab edits.
    pub fn url_bar(&self) -> &Entity<UrlBar> {
        &self.url_bar
    }

    /// The Headers tab.
    pub fn headers(&self) -> &Entity<Headers> {
        &self.headers
    }

    /// The Auth tab.
    pub fn auth_tab(&self) -> &Entity<AuthTab> {
        &self.auth_tab
    }

    /// The response view below the request — where a send's result is shown.
    pub fn response_view(&self) -> &Entity<ResponseView> {
        &self.response_view
    }

    /// Why the variables are not JSON, naming the line and column.
    pub fn variables_error(&self) -> Option<&GraphQlError> {
        self.variables_error.as_ref()
    }

    /// Why the last send failed, if it did.
    pub fn inline_error(&self) -> Option<&InlineError> {
        self.inline_error.as_ref()
    }

    /// The named operations the picker lists.
    pub fn operation_names(&self) -> &[String] {
        &self.operation_names
    }

    /// The query editor's completion popover (schema completions).
    pub fn query_completion(&self) -> &Entity<VariableAutocomplete> {
        &self.query_completion
    }

    /// The variable scopes in effect.
    pub(crate) fn scopes(&self) -> &ScopeStack {
        &self.scopes
    }

    /// Where the keychain-held secrets come from.
    pub(crate) fn secret_sources(&self) -> &SecretSources {
        &self.secret_sources
    }

    /// Whether a send is in flight.
    pub fn is_sending(&self) -> bool {
        self.pending_send.is_some()
    }

    /// The scopes every field highlights against and the send resolves with.
    pub fn set_scopes(&mut self, scopes: ScopeStack, cx: &mut Context<Self>) {
        let url = &self.draft.url;
        let key_changed = crate::graphql_schema_bar::cache_url(url, &self.scopes)
            != crate::graphql_schema_bar::cache_url(url, &scopes);
        self.scopes = Arc::new(scopes);
        self.refresh_highlights(cx);
        self.recheck_showing_warning(cx);
        // Another environment is another endpoint: show the schema cached for it.
        if key_changed {
            self.load_cached_schema(cx);
        }
    }

    /// Where the send's secret values come from (the HTTP editor's `SecretSources`).
    pub fn set_secret_sources(&mut self, sources: SecretSources, cx: &mut Context<Self>) {
        self.auth_tab
            .update(cx, |tab, _| tab.set_secret_sources(sources.clone()));
        let hover = self.url_bar.read(cx).hover().clone();
        hover.update(cx, |hover, cx| {
            hover.set_secret_sources(sources.clone(), cx)
        });
        self.secret_sources = sources;
        self.refresh_line(cx);
        self.recheck_showing_warning(cx);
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

    /// Bind this tab to the workspace whose installation key is `installation_key`
    /// (`None`: unbound): its sends record it and read their OAuth 2.0 token under it,
    /// and its Auth tab obtains, shows and clears the token under it — the HTTP editor's
    /// own binding (`oauth2_form::bind_installation_key`).
    pub fn bind_installation_key(
        &mut self,
        installation_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        oauth2_form::bind_installation_key(self, installation_key, cx);
    }

    /// The installation key this tab's sends record and read their token under.
    pub fn installation_key(&self) -> Option<&str> {
        self.installation_key.as_deref()
    }

    /// The installation key of the workspace this tab is restored bound to
    /// (`restore_binding`); `None` for a tab never bound with the keychain.
    pub fn restore_binding(&self) -> Option<&str> {
        self.restore_binding.as_deref()
    }

    /// Remember `workspace_key` as the workspace this tab comes back bound to after a
    /// restart (`restore_binding`) — the HTTP editor's own rule.
    pub fn set_restore_binding(&mut self, workspace_key: String) {
        self.restore_binding = Some(workspace_key);
    }

    /// Why the wire keeps this tab unbound, when it does (`workspace_connect`).
    pub fn kept_unbound(&self) -> Option<KeptUnbound> {
        self.kept_unbound
    }

    /// What the open workspace means for this tab — what a test reads.
    pub fn workspace_connect(&self) -> &WorkspaceConnect {
        &self.workspace_connect
    }

    /// The scope wire's word on this tab (`workspace_connect`); its Auth tab's picker
    /// follows it.
    pub fn set_workspace_connect(&mut self, connect: WorkspaceConnect, cx: &mut Context<Self>) {
        if self.workspace_connect != connect {
            cx.notify();
        }
        // The reason sticks, and is saved with the draft (`workspace_connect`).
        if self.kept_unbound.is_none() {
            self.kept_unbound = connect.kept_unbound();
        }
        // Stored even when it shows the same: the newest handler names the newest open.
        self.workspace_connect = connect.clone();
        self.auth_tab
            .update(cx, |tab, cx| tab.set_workspace_connect(connect, cx));
        self.refresh_line(cx);
    }

    /// The notice's Connect.
    pub fn connect_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_connect
            .connect_then(window, cx, |_window, _cx| {});
    }

    /// Move focus into the URL field.
    pub fn focus_url_bar(&self, window: &mut Window, cx: &mut App) {
        self.url_bar.update(cx, |bar, cx| bar.focus_url(window, cx));
    }

    /// Choose the operation the send runs (the picker's entries land here).
    pub fn set_operation_name(&mut self, name: String, cx: &mut Context<Self>) {
        self.draft.operation_name = Some(name);
        self.refresh_operation_kind();
        cx.notify();
    }

    fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        let scopes = self.scopes.clone();
        self.url_bar
            .update(cx, |bar, cx| bar.set_scopes(scopes.clone(), cx));
        self.headers
            .update(cx, |headers, cx| headers.set_scopes(scopes.clone(), cx));
        self.auth_tab
            .update(cx, |tab, cx| tab.set_scopes(scopes.clone(), cx));
        let kept = self.query_input.read(cx).highlights().to_vec();
        variable_highlight::apply_to_area(&self.query_input, &scopes, cx);
        self.restore_underlines(kept, cx);
        variable_highlight::apply_to_area(&self.variables_input, &scopes, cx);
        self.refresh_line(cx);
    }

    /// The shared tabs see the request as the pipeline will (auto headers follow it).
    fn refresh_auto_headers(&mut self, cx: &mut Context<Self>) {
        let shape = http_shape(&self.draft);
        self.headers
            .update(cx, |headers, cx| headers.draft_changed(&shape, cx));
        self.refresh_line(cx);
    }

    fn on_url_bar_event(
        &mut self,
        _url_bar: &Entity<UrlBar>,
        event: &UrlBarEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The method is fixed at POST; only URL edits reach the draft.
        if *event != UrlBarEvent::UrlChanged {
            return;
        }
        let url = self.url_bar.read(cx).url(cx);
        self.auth_tab
            .update(cx, |tab, cx| tab.set_request_url(&url, cx));
        let url_changed = self.draft.url != url;
        self.draft.url = url;
        self.draft_edited(cx);
        self.refresh_auto_headers(cx);
        if url_changed {
            self.load_cached_schema(cx);
        }
        cx.notify();
    }

    fn on_headers_event(
        &mut self,
        _headers: &Entity<Headers>,
        event: &HeadersEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HeadersEvent::RowsChanged => {
                self.draft.headers = self.headers.read(cx).rows(cx);
                let disabled = self
                    .headers
                    .read(cx)
                    .draft_settings()
                    .disabled_auto_headers
                    .clone();
                let mut settings = self.draft.settings.take().unwrap_or_default();
                settings.disabled_auto_headers = disabled;
                self.draft.settings =
                    (settings != api_model::RequestSettings::default()).then_some(settings);
            }
        }
        self.draft_edited(cx);
        self.refresh_auto_headers(cx);
        cx.notify();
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
            AuthTabEvent::OAuth2Token(request) => {
                return oauth2_form::run_oauth2_token_request(self, *request, cx);
            }
        }
        self.refresh_auto_headers(cx);
        cx.notify();
    }

    /// The Settings tab changed one override: the draft's settings follow it.
    fn on_settings_tab_event(
        &mut self,
        _settings_tab: &Entity<SettingsTab>,
        event: &SettingsTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsTabEvent::SettingChanged(change) => {
                let mut settings = self.draft.settings.take().unwrap_or_default();
                change.apply(&mut settings);
                self.draft.settings =
                    (settings != api_model::RequestSettings::default()).then_some(settings);
            }
        }
        self.draft_edited(cx);
        cx.notify();
    }

    fn on_query_event(
        &mut self,
        _area: &Entity<TextArea>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        self.draft.query = self.query_input.read(cx).text();
        self.query_beautify_error = None;
        // The card described the text under the pointer before this edit.
        self.clear_query_hover(cx);
        self.operation_names = graphql::operation_names(&self.draft.query);
        // With several operations the server needs a name: keep the chosen one while
        // the document still has it, else the first. With one or none it is implied.
        if self.operation_names.len() > 1 {
            let chosen_exists = self
                .draft
                .operation_name
                .as_ref()
                .is_some_and(|name| self.operation_names.contains(name));
            if !chosen_exists {
                self.draft.operation_name = self.operation_names.first().cloned();
            }
        } else {
            self.draft.operation_name = None;
            self.operation_menu = None;
            self._operation_menu_subscription = None;
        }
        self.refresh_operation_kind();
        self.draft_edited(cx);
        self.mark_diagnostics_stale();
        let kept = self.query_input.read(cx).highlights().to_vec();
        variable_highlight::apply_to_area(&self.query_input, &self.scopes, cx);
        self.restore_underlines(kept, cx);
        self.schedule_validation(cx);
        self.schedule_builder_parse(cx);
        cx.notify();
    }

    fn on_variables_event(
        &mut self,
        _area: &Entity<TextArea>,
        event: &TextInputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        self.draft.variables = self.variables_input.read(cx).text();
        self.variables_error = variables_error_of(&self.draft);
        self.variables_count = variables_count_of(&self.draft.variables);
        self.variables_beautify_error = None;
        self.draft_edited(cx);
        variable_highlight::apply_to_area(&self.variables_input, &self.scopes, cx);
        cx.notify();
    }

    /// Beautify the query: one undoable edit, or — for a document the printer
    /// cannot read — the text left exactly as it is and the reason under the editor.
    ///
    /// `Decision:` unlike the body tab's Beautify this formats on the foreground: a
    /// query is small, and a recorded edit needs the window the click hands us.
    pub fn beautify_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.query_input.read(cx).text();
        match graphql_format::format_graphql(&text) {
            Ok(formatted) => {
                if formatted != text {
                    self.query_input
                        .update(cx, |area, cx| area.replace_all(&formatted, window, cx));
                }
                self.query_beautify_error = None;
            }
            Err(error) => {
                self.query_beautify_error = Some(SharedString::from(format!(
                    "Beautify could not format this query: {error}."
                )));
            }
        }
        cx.notify();
    }

    /// Beautify the variables with the body tab's JSON formatter (the response
    /// viewer's Pretty one); JSON it cannot parse is left as it is, with the reason.
    pub fn beautify_variables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.variables_input.read(cx).text();
        if text.trim().is_empty() {
            return;
        }
        match Formatter::Json.format(text.as_bytes()) {
            Ok(formatted) => {
                if formatted != text {
                    self.variables_input
                        .update(cx, |area, cx| area.replace_all(&formatted, window, cx));
                }
                self.variables_beautify_error = None;
            }
            Err(error) => {
                self.variables_beautify_error = Some(SharedString::from(format!(
                    "Beautify could not format these variables: {error}."
                )));
            }
        }
        cx.notify();
    }

    /// Why the last query Beautify left the text as it was.
    pub fn query_beautify_error(&self) -> Option<&SharedString> {
        self.query_beautify_error.as_ref()
    }

    /// Why the last variables Beautify left the text as it was.
    pub fn variables_beautify_error(&self) -> Option<&SharedString> {
        self.variables_beautify_error.as_ref()
    }

    /// The schema Explorer.
    pub fn explorer(&self) -> &Entity<GraphQlExplorer> {
        &self.explorer
    }

    fn sync_explorer(&mut self, cx: &mut Context<Self>) {
        let state = match self.schema_status() {
            crate::graphql_schema_bar::SchemaStatus::None => ExplorerState::NoSchema,
            crate::graphql_schema_bar::SchemaStatus::Fetching => ExplorerState::Fetching,
            crate::graphql_schema_bar::SchemaStatus::Failed(message) => {
                ExplorerState::Failed(message.clone())
            }
            crate::graphql_schema_bar::SchemaStatus::Loaded { .. } => ExplorerState::Loaded,
        };
        let schema = self.schema();
        let line = self.schema_line();
        self.explorer.update(cx, |explorer, cx| {
            explorer.set_schema(schema, state, cx);
            explorer.set_schema_line(Some(line), cx);
        });
    }

    fn on_explorer_event(
        &mut self,
        _explorer: &Entity<GraphQlExplorer>,
        event: &ExplorerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ExplorerEvent::Insert(text) => {
                let caret_placed = self.query_caret_placed;
                self.query_input.update(cx, |area, cx| {
                    let (range, text) = if caret_placed {
                        (area.selected_range(), text.clone())
                    } else {
                        let (offset, text) =
                            crate::graphql_explorer::insertion_without_caret(&area.text(), text);
                        (offset..offset, text)
                    };
                    area.replace_range(range, &text, window, cx);
                });
                let focus = self.query_input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            ExplorerEvent::FetchSchema => self.fetch_schema(window, cx),
            ExplorerEvent::CancelFetch => self.cancel_schema_fetch(cx),
            ExplorerEvent::ToggledCollapsed => cx.notify(),
            ExplorerEvent::LoadSchemaFile => self.load_schema_file(window, cx),
            ExplorerEvent::Toggle(path) => self.toggle_builder_path(path, window, cx),
            ExplorerEvent::ArgumentValue { path, value } => {
                self.set_builder_argument_value(path, value, window, cx)
            }
        }
    }

    fn handle_toggle_explorer(
        &mut self,
        _: &pustman_actions::graphql::ToggleSchemaExplorer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.explorer.update(cx, |explorer, cx| {
            let collapsed = explorer.is_collapsed();
            explorer.set_collapsed(!collapsed, cx)
        });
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

    fn open_operation_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation_menu.is_some() {
            return;
        }
        let editor = cx.weak_entity();
        let names = self.operation_names.clone();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            for name in names {
                let editor = editor.clone();
                menu = menu.entry(name.clone(), move |_event, _window, cx| {
                    if editor
                        .update(cx, |editor, cx| editor.set_operation_name(name.clone(), cx))
                        .is_err()
                    {
                        // The tab closed while the menu was open; nothing to choose for.
                    }
                });
            }
            menu
        });
        let subscription = cx.subscribe_in(&menu, window, Self::on_operation_menu_event);
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.operation_menu = Some(menu);
        self._operation_menu_subscription = Some(subscription);
        cx.notify();
    }

    fn on_operation_menu_event(
        &mut self,
        _menu: &Entity<ContextMenu>,
        event: &ContextMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != ContextMenuEvent::Dismissed {
            return;
        }
        self.operation_menu = None;
        self._operation_menu_subscription = None;
        window.focus(&self.operation_focus, cx);
        cx.notify();
    }

    /// An edit makes the last send's failure stale, and re-checks a showing warning
    /// bar so it names what the request has now — or goes once nothing is unresolved.
    fn draft_edited(&mut self, cx: &mut Context<Self>) {
        self.inline_error = None;
        self.refresh_line(cx);
        self.recheck_showing_warning(cx);
    }

    /// Re-check a showing warning bar against the draft, scopes and keychain as they are
    /// now: it names what is still unresolved, or goes once nothing is — a secret set in
    /// the variables editor takes it down without another send.
    fn recheck_showing_warning(&mut self, cx: &mut Context<Self>) {
        if self.unresolved_warning.is_none() {
            return;
        }
        let checked = graphql::to_http_request(&self.draft)
            .ok()
            .and_then(|sent| self.presend_check(&sent, &self.auth_ancestors(cx)).ok())
            .and_then(|warnings| {
                unresolved_names(&warnings).map(|names| UnresolvedWarning::new(names.to_vec()))
            });
        if checked != self.unresolved_warning {
            self.unresolved_warning = checked;
            cx.notify();
        }
    }

    fn handle_send(&mut self, _: &Send, _window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_subscription() {
            self.toggle_subscription(cx);
            return;
        }
        self.start_send(cx);
    }

    fn handle_cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_subscribed() {
            self.unsubscribe(cx);
            return;
        }
        if !self.is_sending() {
            cx.propagate();
            return;
        }
        self.cancel_send(cx);
    }

    fn handle_focus_url_bar(
        &mut self,
        _: &FocusUrlBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_url_bar(window, cx);
    }

    /// Send the draft through [`HttpClient::send_graphql`]. Variables that are not JSON
    /// stop it before anything goes out (the error under the variables names the spot),
    /// and a draft using unresolved `{{variables}}` raises the shared warning bar instead
    /// of sending (REQ-VAR-07) — "Send anyway" is the only way past it.
    pub fn start_send(&mut self, cx: &mut Context<Self>) {
        self.begin_send(cx, false);
    }

    /// The warning bar's "Send anyway": send with the unresolved names left literal.
    fn send_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unresolved_warning = None;
        self.begin_send(cx, true);
        // The button this click landed on is gone with the bar.
        window.focus(&self.focus_handle, cx);
    }

    /// Dismiss the bar without sending; the next send re-checks.
    fn dismiss_unresolved_warning(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unresolved_warning = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// The warning bar's state — [`Some`] while a send would use unresolved variables.
    pub fn unresolved_warning(&self) -> Option<&UnresolvedWarning> {
        self.unresolved_warning.as_ref()
    }

    /// The parents' auths, nearest first, as the Auth tab previews them.
    pub(crate) fn auth_ancestors(&self, cx: &App) -> Vec<Auth> {
        self.auth_tab
            .read(cx)
            .parents()
            .iter()
            .map(|(_, auth)| auth.clone())
            .collect()
    }

    /// The HTTP editor's pre-send check (REQ-VAR-07) on the request as it goes on the
    /// wire — URL, headers, auth, query and variables — minus the names the keychain
    /// resolves at send.
    fn presend_check(
        &self,
        sent: &HttpRequest,
        ancestors: &[Auth],
    ) -> Result<Vec<Warning>, PipelineError> {
        let ancestors: Vec<&Auth> = ancestors.iter().collect();
        presend_warnings(sent, &ancestors, &self.scopes, &mut DynamicValues::new())
            .map(|warnings| drop_keychain_resolved(warnings, &self.scopes, &self.secret_sources))
    }

    fn begin_send(&mut self, cx: &mut Context<Self>, send_unresolved: bool) {
        // Whatever this send ends in, the previous send's failure is not its story.
        self.inline_error = None;
        let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        else {
            self.inline_error = Some(InlineError {
                message: String::from("Pustman's HTTP client is not available."),
                fix: String::from("Restart the app — the request was not sent."),
            });
            cx.notify();
            return;
        };
        let sent = match graphql::to_http_request(&self.draft) {
            Ok(sent) => sent,
            Err(error) => {
                self.reject_variables(error, cx);
                return;
            }
        };
        let ancestors = self.auth_ancestors(cx);
        let warnings = match self.presend_check(&sent, &ancestors) {
            Ok(warnings) => warnings,
            Err(error) => {
                self.unresolved_warning = None;
                self.fail_send(&sent, &error, &[], None, cx);
                return;
            }
        };
        if !send_unresolved && let Some(names) = unresolved_names(&warnings) {
            self.unresolved_warning = Some(UnresolvedWarning::new(names.to_vec()));
            crate::send::supersede_secret_failure(&self.response_view, &mut self.inline_error, cx);
            cx.notify();
            return;
        }
        self.unresolved_warning = None;
        let input = GraphQlSendInput {
            request: self.draft.clone(),
            ancestors: ancestors.clone(),
            scopes: self.scopes.as_ref().clone(),
            secrets: self.secret_sources.store.clone(),
            secret_key: self.secret_sources.key_of.clone(),
        };
        // This send's own inputs, HTTP-shaped as the pipeline prepares them, for the
        // set-secret panel's re-check should it fail on an unresolved secret.
        let captured = Arc::new(SendInput {
            request: sent.clone(),
            ancestors,
            scopes: input.scopes.clone(),
            secrets: Arc::clone(&input.secrets),
            secret_key: Arc::clone(&input.secret_key),
        });
        let owner = SendOwner::from(cx.entity_id());
        let installation_key = self.installation_key.clone();
        let send = client.update(cx, |client, cx| {
            client.send_graphql(owner, input, installation_key, cx)
        });
        let send_task = match send {
            Ok(task) => task,
            Err(error) => {
                self.reject_variables(error, cx);
                return;
            }
        };
        self.response_view.update(cx, |view, cx| view.clear(cx));
        self.pending_send = Some(cx.spawn(async move |this, cx| {
            let result = send_task.await;
            if this
                .update(cx, |editor, cx| {
                    editor.finish_send(result, sent, warnings, captured, cx)
                })
                .is_err()
            {
                // The tab closed while the request was in flight.
            }
        }));
        cx.notify();
    }

    /// Variables that are not JSON: nothing is sent, and the Query tab — where the
    /// error names the line and column — comes forward.
    fn reject_variables(&mut self, error: GraphQlError, cx: &mut Context<Self>) {
        self.variables_error = Some(error);
        self.unresolved_warning = None;
        self.active_tab = QUERY_TAB_INDEX;
        self.tab_bar
            .update(cx, |bar, cx| bar.set_selected(QUERY_TAB_INDEX, cx));
        cx.notify();
    }

    /// Cancel the send in flight.
    pub fn cancel_send(&mut self, cx: &mut Context<Self>) {
        self.pending_send = None;
        if let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        {
            let owner = SendOwner::from(cx.entity_id());
            client.update(cx, |client, cx| client.cancel_as(owner, cx));
        }
        self.response_view
            .update(cx, |view, cx| view.set_error(TransportError::Cancelled, cx));
        cx.notify();
    }

    fn cancel_on_release(&mut self, owner: SendOwner, cx: &mut App) {
        if self.schema_bar.pending_fetch.take().is_some()
            && let Some(client) = cx
                .try_global::<RequestClient>()
                .map(|client| client.0.clone())
        {
            let schema_owner = SendOwner::from(self.query_input.entity_id());
            client.update(cx, |client, cx| client.cancel_as(schema_owner, cx));
        }
        if self.pending_send.take().is_none() {
            return;
        }
        if let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        {
            client.update(cx, |client, cx| client.cancel_as(owner, cx));
        }
    }

    /// The send ended: the response (and its GraphQL errors) in the viewer, or the
    /// failure inline and in the viewer's error panel. One Console write either way,
    /// carrying the send's warnings; a cancel is recorded by `console::watch` from the
    /// client's own event.
    fn finish_send(
        &mut self,
        result: Result<SendOutcome, PipelineError>,
        sent: HttpRequest,
        warnings: Vec<Warning>,
        captured: Arc<SendInput>,
        cx: &mut Context<Self>,
    ) {
        self.pending_send = None;
        match result {
            Ok(outcome) => {
                if cx.try_global::<ConsoleStore>().is_some() {
                    record_outcome_as(graphql::PROTOCOL, &outcome, cx);
                }
                self.response_view.update(cx, |view, cx| {
                    view.set_response_with_protocol(outcome.response, Some(graphql::PROTOCOL), cx)
                });
            }
            Err(PipelineError::Transport(TransportError::Cancelled)) => {
                self.response_view
                    .update(cx, |view, cx| view.set_error(TransportError::Cancelled, cx));
            }
            Err(error) => self.fail_send(&sent, &error, &warnings, Some(captured), cx),
        }
        cx.notify();
    }

    /// A send that failed before or at the transport: its Console Error entry and the
    /// warnings it carried, then the failure inline and in the viewer's error panel. On
    /// an unresolved secret THIS send's inputs go to the set-secret panel with the
    /// error, so its re-check can never capture another tab's request.
    fn fail_send(
        &mut self,
        sent: &HttpRequest,
        error: &PipelineError,
        warnings: &[Warning],
        captured: Option<Arc<SendInput>>,
        cx: &mut Context<Self>,
    ) {
        // An earlier send still in flight is cancelled at the client too.
        if self.pending_send.take().is_some() {
            crate::send::cancel_client_send(SendOwner::from(cx.entity_id()), cx);
        }
        if cx.try_global::<ConsoleStore>().is_some() {
            record_error_as(graphql::PROTOCOL, Some(sent), error, cx);
            record_warnings_as(graphql::PROTOCOL, Some(sent), warnings, cx);
        }
        self.inline_error = Some(match error {
            PipelineError::Transport(error) => InlineError {
                message: error.user_message(),
                fix: error.suggested_fix().to_string(),
            },
            PipelineError::Resolve(error) => InlineError {
                message: error.to_string(),
                fix: String::from("Check the variables this request references."),
            },
            PipelineError::OAuthTokenMissing { reason } => InlineError {
                message: reason.user_message(),
                fix: reason.suggested_fix().to_string(),
            },
        });
        self.response_view.update(cx, |view, cx| view.clear(cx));
        if let PipelineError::Transport(error) = error {
            let failed_send =
                captured.filter(|_| matches!(error, TransportError::UnresolvedSecret { .. }));
            self.response_view.update(cx, |view, cx| {
                view.set_send_error(error.clone(), failed_send, cx)
            });
        }
        cx.notify();
    }

    /// Save the draft as a `.graphql.json` item (REQ-WSP-01) through `save`'s one path,
    /// the HTTP tab's own: to the file the workspace holds it in now, or — with none
    /// there — through the "Save to…" picker.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        save_tab(self, window, cx);
    }

    /// Whether the request's file went away under this tab.
    pub fn file_gone(&self) -> bool {
        self.file_gone
    }

    /// The collection and folder names over this request, `None` while unsaved.
    pub fn location(&self) -> Option<&[String]> {
        self.location.as_deref()
    }

    fn render_url_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let hover = self.url_bar.read(cx).hover().clone();
        let in_flight = self.is_sending();
        h_flex()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .min_w_0()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px_to_rems(PICKER_HEIGHT_PX + 4.))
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
                            .id(ElementId::Name(SharedString::new_static("graphql-method")))
                            .tooltip(
                                Tooltip::text("GraphQL — sent as a POST with a JSON body")
                                    .builder(),
                            )
                            .child(
                                div()
                                    .font_buffer(cx)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_ui_size(TextSize::Default, cx)
                                    .text_color(cx.theme().status().request_graphql)
                                    .child(SharedString::new_static("GQL")),
                            )
                            // Figma 110:8333 draws the method slot's chevron here too.
                            .gap(DynamicSpacing::Base04.rems(cx))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::Small)
                                    .color(Color::Muted),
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
            .children(in_flight.then(|| {
                Label::new(SharedString::new_static("Sending…"))
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            }))
            .child(if self.shows_subscription() {
                self.render_subscribe_button(cx)
            } else {
                self.render_send_button(in_flight, cx)
            })
            .into_any_element()
    }

    /// Subscribe / Unsubscribe in Send's place for a `subscription` operation.
    fn render_subscribe_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let live = self.is_subscribed();
        Button::new(
            "graphql-subscribe",
            SharedString::new_static(if live { "Unsubscribe" } else { "Subscribe" }),
        )
        .style(if live {
            ButtonStyle::Outlined
        } else {
            ButtonStyle::Filled
        })
        .size(ButtonSize::Large)
        .when(!live, |button| button.start_icon(Icon::new(IconName::Play)))
        .tooltip(if live {
            Tooltip::for_action("Stop the subscription", &Cancel)
        } else {
            Tooltip::for_action("Subscribe", &Send)
        })
        .on_click(cx.listener(|this, _event, _window, cx| this.toggle_subscription(cx)))
        .into_any_element()
    }

    fn render_send_button(&self, in_flight: bool, cx: &mut Context<Self>) -> AnyElement {
        Button::new(
            "graphql-send",
            SharedString::new_static(if in_flight { "Cancel" } else { "Send" }),
        )
        .style(if in_flight {
            ButtonStyle::Outlined
        } else {
            ButtonStyle::Filled
        })
        .size(ButtonSize::Large)
        .when(!in_flight, |button| {
            button.start_icon(Icon::new(IconName::Send))
        })
        .tooltip(if in_flight {
            Tooltip::for_action("Cancel the request in flight", &Cancel)
        } else {
            Tooltip::for_action("Send", &Send)
        })
        .on_click(cx.listener(|this, _event, _window, cx| {
            if this.is_sending() {
                this.cancel_send(cx);
            } else {
                this.start_send(cx);
            }
        }))
        .into_any_element()
    }

    fn render_inline_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let error = self
            .inline_error
            .as_ref()
            .filter(|error| !error.is_shown_by(self.response_view.read(cx)))?;
        Some(
            v_flex()
                .id(ElementId::Name(SharedString::new_static(
                    GRAPHQL_INLINE_ERROR_SELECTOR,
                )))
                .debug_selector(|| GRAPHQL_INLINE_ERROR_SELECTOR.to_string())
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
                .into_any_element(),
        )
    }

    fn render_operation_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.operation_names.len() < 2 {
            return None;
        }
        let chosen = self
            .draft
            .operation_name
            .clone()
            .unwrap_or_else(|| String::from("Choose…"));
        Some(
            h_flex()
                .debug_selector(|| OPERATION_PICKER_SELECTOR.to_string())
                .items_center()
                .gap(DynamicSpacing::Base04.rems(cx))
                .child(
                    Label::new(SharedString::new_static("Operation"))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .child(
                    h_flex()
                        .relative()
                        .min_w_0()
                        .child(
                            div()
                                .debug_selector(|| OPERATION_TRIGGER_SELECTOR.to_string())
                                .child(
                                    Button::new(
                                        ElementId::from(&self.operation_focus),
                                        SharedString::from(chosen),
                                    )
                                    .size(ButtonSize::Medium)
                                    .end_icon(
                                        Icon::new(IconName::ChevronDown).size(IconSize::Small),
                                    )
                                    .tooltip(Tooltip::text(
                                        "Choose which operation in the document the send runs",
                                    ))
                                    .focus_handle(self.operation_focus.clone())
                                    .on_click(cx.listener(
                                        |this, _event, window, cx| {
                                            this.open_operation_menu(window, cx)
                                        },
                                    )),
                                ),
                        )
                        .children(floating_menu(
                            &self.operation_menu,
                            px_to_rems(PICKER_HEIGHT_PX),
                            cx,
                        )),
                )
                .into_any_element(),
        )
    }

    /// The Query tab (Figma 110:8333): the Explorer panel at the left and the editor
    /// column — its toolbar, the query, its problems and the variables — at the right.
    fn render_query_tab(&self, query_focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let query_frame = editor_frame(
            "graphql-query",
            "GraphQL query",
            self.query_completion.clone().into_any_element(),
            cx,
        )
        // The query area draws no ring of its own inside the popover wrapper; the
        // frame is its one focus ring.
        .when(query_focused, |frame| {
            frame.border_color(cx.theme().colors().border_focused)
        })
        .on_mouse_move(
            cx.listener(|this, event: &gpui::MouseMoveEvent, _window, cx| {
                this.hover_query_at(event.position, cx)
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
            if !*hovered {
                this.clear_query_hover(cx)
            }
        }))
        // Four lines stay in view however many problems the strip lists.
        .min_h(px_to_rems(QUERY_MIN_HEIGHT_PX));
        let query_frame = query_frame.when(self.draft.query.is_empty(), |frame| {
            frame.child(render_query_empty_state(cx))
        });
        let query = v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(self.render_query_toolbar(cx))
            .child(query_frame)
            .children(self.render_query_diagnostics(cx))
            .children(self.render_schema_hover(cx))
            .children(
                self.query_beautify_error
                    .clone()
                    .map(|message| error_row(QUERY_BEAUTIFY_ERROR_SELECTOR, message, cx)),
            );
        let variables_open = self.variables_open(cx);
        let header = self.render_variables_header(variables_open, cx);
        let editors = v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .gap(DynamicSpacing::Base04.rems(cx));
        let editors = if variables_open {
            let variables = v_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .gap(DynamicSpacing::Base02.rems(cx))
                .child(header)
                .child(editor_frame(
                    "graphql-variables",
                    "GraphQL variables (JSON)",
                    self.variables_input.clone().into_any_element(),
                    cx,
                ))
                .children(self.variables_error.as_ref().map(|error| {
                    error_row(
                        VARIABLES_ERROR_SELECTOR,
                        SharedString::from(error.to_string()),
                        cx,
                    )
                }))
                .children(
                    self.variables_beautify_error
                        .clone()
                        .map(|message| error_row(VARIABLES_BEAUTIFY_ERROR_SELECTOR, message, cx)),
                );
            let stacked = ResizableSplit::new(
                cx.entity_id(),
                COLUMNS_HANDLE_SELECTOR,
                (
                    ElementId::from(&self.columns_focus),
                    COLUMNS_HANDLE_SELECTOR,
                ),
                SplitAxis::Vertical,
                workspace::PaneSplits::get(cx).query_variables,
                &self.columns_focus,
            )
            .label(SharedString::new_static(
                "Resize the Query and Variables editors",
            ))
            .min_first(px_to_rems(self.query_pane_min_px()))
            .min_second(px_to_rems(STACKED_EDITOR_MIN_PX))
            .on_resize(|fraction, _window, cx| {
                let splits = workspace::PaneSplits::get(cx);
                workspace::PaneSplits::set(
                    workspace::PaneSplits {
                        query_variables: *fraction,
                        ..splits
                    },
                    cx,
                );
            })
            .first(query)
            .second(variables);
            editors.child(div().flex_1().min_h_0().min_w_0().child(stacked))
        } else {
            editors
                .child(div().flex_1().min_h_0().min_w_0().child(query))
                .child(header)
        };
        // The Docs column shows only while its button has it open, and hides with the
        // Explorer; with nothing selected it says how to fill it. The editors take the
        // freed width.
        let explorer = self.explorer.read(cx);
        let docs_shown = !explorer.is_collapsed() && explorer.docs_open();
        let docs = explorer.docs().clone();
        let docs_content = if docs.read(cx).is_empty() {
            div()
                .debug_selector(|| DOCS_PLACEHOLDER_SELECTOR.to_string())
                .pt(DynamicSpacing::Base08.rems(cx))
                .child(
                    Label::new(SharedString::new_static(
                        "Select a field in the Explorer to see its docs.",
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
                .into_any_element()
        } else {
            docs.into_any_element()
        };
        h_flex()
            .size_full()
            .min_h_0()
            .items_start()
            .gap(DynamicSpacing::Base12.rems(cx))
            .child(self.explorer.clone())
            .when(docs_shown, |row| {
                row.child(
                    div()
                        .w(px_to_rems(DOCS_WIDTH_PX))
                        .min_w(px_to_rems(DOCS_MIN_WIDTH_PX))
                        .h_full()
                        .min_h_0()
                        .pr(DynamicSpacing::Base08.rems(cx))
                        .border_r_1()
                        .border_color(cx.theme().colors().border_variant)
                        .child(docs_content),
                )
            })
            .child(editors.when(docs_shown, |editors| {
                editors.min_w(px_to_rems(EDITORS_MIN_WIDTH_PX))
            }))
            .into_any_element()
    }

    /// The editor column's 28 px toolbar: "Query", the operation it runs, Beautify.
    fn render_query_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = self.render_operation_picker(cx);
        let operation = picker
            .is_none()
            .then(|| self.operation_names.first().cloned())
            .flatten()
            .map(|name| {
                div().min_w_0().overflow_hidden().child(
                    Label::new(SharedString::from(format!("Operation: {name}")))
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate(),
                )
            });
        h_flex()
            .h(px_to_rems(TOOLBAR_HEIGHT_PX))
            .flex_none()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base08.rems(cx))
            .child(
                Label::new(SharedString::new_static("Query"))
                    .size(LabelSize::Small)
                    .weight(gpui::FontWeight::MEDIUM),
            )
            .children(operation)
            .children(picker)
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .debug_selector(|| QUERY_BEAUTIFY_SELECTOR.to_string())
                    .child(
                        Button::new(
                            ElementId::Name(SharedString::new_static(QUERY_BEAUTIFY_SELECTOR)),
                            SharedString::new_static("Beautify"),
                        )
                        .size(ButtonSize::Medium)
                        .style(ButtonStyle::Outlined)
                        .start_icon(Icon::new(IconName::Braces).size(IconSize::Small))
                        .tooltip(Tooltip::text("Format the query with two-space indent"))
                        .on_click(
                            cx.listener(|this, _event, window, cx| this.beautify_query(window, cx)),
                        ),
                    ),
            )
    }
}

/// The empty query's centred state: a braces icon, "Start a query" and the hint. It
/// takes no clicks, so a click anywhere still lands in the editor below it.
fn render_query_empty_state(cx: &App) -> impl IntoElement {
    v_flex()
        .debug_selector(|| QUERY_EMPTY_SELECTOR.to_string())
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .gap(DynamicSpacing::Base04.rems(cx))
        .px(DynamicSpacing::Base16.rems(cx))
        .child(
            Icon::new(IconName::Braces)
                .size(IconSize::Medium)
                .color(Color::Muted),
        )
        .child(
            Label::new(SharedString::new_static("Start a query")).weight(gpui::FontWeight::MEDIUM),
        )
        .child(
            div().text_center().child(
                Label::new(SharedString::new_static(QUERY_HINT))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            ),
        )
}

/// The query editor's floor: about four lines of code under the strip.
const QUERY_MIN_HEIGHT_PX: f32 = 88.;

/// The editor column's toolbar height (Figma 110:8333).
const TOOLBAR_HEIGHT_PX: f32 = 28.;

/// A code editor's box: the border, the focus ring the host draws, and the inset.
fn editor_frame(
    id: &'static str,
    label: &'static str,
    area: AnyElement,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(ElementId::Name(SharedString::new_static(id)))
        .role(Role::Group)
        .aria_label(SharedString::new_static(label))
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().colors().border)
        .rounded_sm()
        .bg(cx.theme().colors().editor_background)
        // Board 25:491 insets the line numbers ~12 px from the frame; the
        // area's own 4 px gutter padding plus this makes up the rest.
        .pl(DynamicSpacing::Base08.rems(cx))
        .pt(DynamicSpacing::Base04.rems(cx))
        .child(area)
}

/// The Docs column's width (board 103:1528 draws it at 340 px between Explorer and Query).
const DOCS_WIDTH_PX: f32 = 340.;
/// The narrowest the Docs column shrinks to.
const DOCS_MIN_WIDTH_PX: f32 = 200.;
/// With Docs open the Query/Variables editors keep this much; the columns give way first.
const EDITORS_MIN_WIDTH_PX: f32 = 400.;

/// What to write in the query editor, under "Start a query" while it is empty.
///
/// `Decision:` Figma 110:8333 mentions Ctrl+Space; completion here opens as you
/// type and has no shortcut, so the hint says that instead.
const QUERY_HINT: &str = "Tick fields in the Explorer, or type here — fields complete as you type.";
/// Test hook: the Variables section's disclosure.
pub const VARIABLES_TOGGLE_SELECTOR: &str = "graphql-variables-toggle";
/// Test hook: the query editor's empty state.
pub const QUERY_EMPTY_SELECTOR: &str = "graphql-query-empty";
/// What to write in the variables editor, shown while it is empty.
const VARIABLES_HINT: &str = "A JSON object, e.g. { \"id\": \"1\" }";

impl GraphQlEditor {
    /// Whether this request's Variables section is open: as the user last left it on
    /// this request in this session, else folded.
    pub fn variables_open(&self, cx: &App) -> bool {
        cx.try_global::<VariablesSections>()
            .and_then(|sections| sections.0.get(&self.draft.id).copied())
            .unwrap_or(false)
    }

    /// Open or fold this request's Variables section; remembered per request.
    pub fn set_variables_open(&mut self, open: bool, cx: &mut Context<Self>) {
        let id = self.draft.id;
        cx.default_global::<VariablesSections>().0.insert(id, open);
        cx.notify();
    }

    fn handle_toggle_variables(
        &mut self,
        _: &ToggleVariables,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = !self.variables_open(cx);
        self.set_variables_open(open, cx);
        if open {
            let focus = self.variables_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// The Variables section's 28 px header: the disclosure, "Variables", "JSON", how
    /// many variables there are, and Beautify while open.
    fn render_variables_header(&self, open: bool, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .h(px_to_rems(TOOLBAR_HEIGHT_PX))
            .flex_none()
            .min_w_0()
            .items_center()
            .gap(DynamicSpacing::Base06.rems(cx))
            .child(
                h_flex()
                    .id(ElementId::Name(SharedString::new_static(
                        VARIABLES_TOGGLE_SELECTOR,
                    )))
                    .debug_selector(|| VARIABLES_TOGGLE_SELECTOR.to_string())
                    .role(Role::Button)
                    .aria_label(SharedString::new_static("Variables"))
                    .aria_expanded(open)
                    .tab_stop(true)
                    .focusable()
                    .cursor_pointer()
                    .h_full()
                    .items_center()
                    .gap(DynamicSpacing::Base06.rems(cx))
                    .tooltip(
                        Tooltip::text(if open {
                            "Fold the variables (ctrl/cmd-shift-v)"
                        } else {
                            "Show the variables (ctrl/cmd-shift-v)"
                        })
                        .builder(),
                    )
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_variables_open(!open, cx)
                    }))
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(
                        Label::new(SharedString::new_static("Variables"))
                            .size(LabelSize::Small)
                            .weight(gpui::FontWeight::MEDIUM),
                    )
                    .child(
                        Label::new(SharedString::new_static("JSON"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .children(
                        self.variables_count
                            .filter(|count| *count > 0)
                            .map(|count| Badge::new(SharedString::from(count.to_string()))),
                    ),
            )
            .child(div().flex_1())
            .when(open, |header| {
                header.child(
                    h_flex()
                        .debug_selector(|| VARIABLES_BEAUTIFY_SELECTOR.to_string())
                        .child(
                            Button::new(
                                ElementId::Name(SharedString::new_static(
                                    VARIABLES_BEAUTIFY_SELECTOR,
                                )),
                                SharedString::new_static("Beautify"),
                            )
                            .size(ButtonSize::Compact)
                            .start_icon(Icon::new(IconName::Braces).size(IconSize::XSmall))
                            .tooltip(Tooltip::text(
                                "Format the variables JSON with even indentation",
                            ))
                            .on_click(cx.listener(
                                |this, _event, window, cx| this.beautify_variables(window, cx),
                            )),
                        ),
                )
            })
            .into_any_element()
    }
}

/// Which requests' Variables sections are open or folded, by request id, for this
/// session.
#[derive(Default)]
struct VariablesSections(std::collections::HashMap<ItemId, bool>);

impl gpui::Global for VariablesSections {}

/// How many top-level variables `text` defines, when it is a JSON object.
fn variables_count_of(text: &str) -> Option<usize> {
    serde_json::from_slice::<serde_json::Value>(text.as_bytes())
        .ok()?
        .as_object()
        .map(serde_json::Map::len)
}

/// A status line under an editor: an error icon and a message that wraps.
fn error_row(selector: &'static str, message: SharedString, cx: &App) -> impl IntoElement {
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
            // Constrained so the message wraps instead of running past the pane.
            div().flex_1().min_w_0().child(
                Label::new(message)
                    .size(LabelSize::Small)
                    .color(Color::Error),
            ),
        )
}

impl OAuth2TokenHost for GraphQlEditor {
    fn token_auth_tab(&self) -> &Entity<AuthTab> {
        &self.auth_tab
    }

    fn store_installation_key(&mut self, installation_key: Option<String>) {
        self.installation_key = installation_key;
    }

    /// The token is obtained with the request's HTTP shape, not the body a send would
    /// carry: the grant reads its URL, headers, auth and settings, and variables that
    /// are not JSON must not stop a token from being obtained.
    fn token_send_input(&self, cx: &App) -> SendInput {
        SendInput {
            request: http_shape(&self.draft),
            ancestors: self.auth_ancestors(cx),
            scopes: self.scopes.as_ref().clone(),
            secrets: self.secret_sources.store.clone(),
            secret_key: self.secret_sources.key_of.clone(),
        }
    }

    fn token_secret_store(&self) -> Arc<dyn SecretStore> {
        self.secret_sources.store.clone()
    }
}

impl SavesToFile for GraphQlEditor {
    fn draft_request(&self) -> Request {
        Request::GraphQl(self.draft.clone())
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

    /// No up-front refusal: the GraphQL tab has no watcher to clear its flag when a file
    /// comes back (`git checkout`), so every save asks the disk, and a still-missing
    /// file flags it again (`save::land_save`).
    fn refusal(&self) -> Option<String> {
        None
    }

    fn mark_gone(&mut self, cx: &mut Context<Self>) {
        self.file_gone = true;
        cx.notify();
    }

    fn adopt_written(&mut self, written: Request, cx: &mut Context<Self>) {
        let Request::GraphQl(written) = written else {
            return;
        };
        if self.draft.name == self.saved.name && self.draft.name != written.name {
            // The tab kept its name; the file's (renamed elsewhere) is the name now.
            self.draft.name = written.name.clone();
        }
        // Exactly the draft that landed: an edit typed while the write ran keeps the tab
        // dirty, and a "save again" asked for meanwhile writes the newer draft.
        self.saved = written;
        if self.save_root.is_some() {
            self.had_file_in = self.save_root.clone();
        }
        self.file_gone = false;
        cx.notify();
    }
}

impl Focusable for GraphQlEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl workspace::Item for GraphQlEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        self.draft.name.clone().into()
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        self.draft != self.saved
    }

    /// Wrapped under [`DRAFT_KEY`] ([`restore_item_kind`]): an HTTP draft and a GraphQL
    /// draft whose preserved fields carry the other kind's keys can never be mistaken
    /// for each other.
    /// A bound tab's wrapper also names its workspace (`restore_binding`).
    fn serialize_draft(&self, _cx: &App) -> Option<String> {
        restore_binding::wrap_marked(
            DRAFT_KEY,
            &self.draft,
            self.restore_binding.as_deref(),
            self.kept_unbound,
        )
    }

    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        Some(self.draft.id.to_string().into())
    }

    /// Quick open's row for this tab: the kind badge and the URL that tells same-named
    /// drafts apart (REQ-UI-05).
    fn search_summary(&self, _cx: &App) -> Option<workspace::SearchSummary> {
        Some(workspace::SearchSummary {
            badge: SharedString::new_static(RequestKind::GraphQl.label()),
            url: self.draft.url.clone().into(),
        })
    }
}

impl Render for GraphQlEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query_focused = self
            .query_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let tab: AnyElement = match self.active_tab {
            AUTH_TAB_INDEX => self.auth_tab.clone().into_any_element(),
            HEADERS_TAB_INDEX => self.headers.clone().into_any_element(),
            SETTINGS_TAB_INDEX => self.settings_tab.clone().into_any_element(),
            _ => self.render_query_tab(query_focused, cx),
        };
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .key_context(REQUEST_EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::handle_send))
            .on_action(cx.listener(Self::handle_cancel))
            .on_action(cx.listener(Self::handle_focus_url_bar))
            .on_action(cx.listener(Self::handle_fetch_schema))
            .on_action(cx.listener(Self::handle_toggle_explorer))
            .on_action(cx.listener(Self::handle_toggle_variables))
            .on_action(cx.listener(Self::handle_next_problem))
            .on_action(cx.listener(Self::handle_previous_problem))
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(
                self.render_request_response_split(
                    v_flex()
                        .size_full()
                        .min_h_0()
                        .min_w_0()
                        .px(DynamicSpacing::Base12.rems(cx))
                        .pt(DynamicSpacing::Base12.rems(cx))
                        .pb(DynamicSpacing::Base08.rems(cx))
                        .gap(DynamicSpacing::Base06.rems(cx))
                        .children(self.unresolved_warning.as_ref().map(|warning| {
                            unresolved_bar(
                                self,
                                warning,
                                cx.listener(|this, _event, window, cx| {
                                    this.send_anyway(window, cx)
                                }),
                                cx.listener(|this, _event, window, cx| {
                                    this.dismiss_unresolved_warning(window, cx)
                                }),
                                cx,
                            )
                        }))
                        .child(crate::breadcrumb::breadcrumb_row(
                            self.location.as_deref(),
                            &self.draft.name,
                            cx.listener(|editor, _event, window, cx| editor.save(window, cx)),
                            None,
                            cx,
                        ))
                        .child(self.render_url_row(cx))
                        .children(self.render_inline_error(cx))
                        .children(render_notice(
                            &self.workspace_connect,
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
                        .child(if self.shows_subscription() {
                            self.render_subscription_pane(cx)
                        } else {
                            self.response_view.clone().into_any_element()
                        })
                        .into_any_element(),
                    cx,
                ),
            )
    }
}

impl GraphQlEditor {
    /// The request above the response, at the GraphQL tab's own fraction
    /// ([`GraphQlSplit`]): the Explorer needs more height than a REST body does.
    ///
    /// `Decision:` a drag here also writes the shared [`workspace::PaneSplits`] request
    /// share, so the split the user last chose is the one REST tabs open at too; only
    /// the untouched GraphQL default differs.
    fn render_request_response_split(
        &self,
        request_content: AnyElement,
        response: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        ResizableSplit::new(
            cx.entity_id(),
            SPLIT_HANDLE_SELECTOR,
            (ElementId::from(&self.split_focus), SPLIT_HANDLE_SELECTOR),
            SplitAxis::Vertical,
            GraphQlSplit::get(cx).request_response,
            &self.split_focus,
        )
        .label(SharedString::new_static(
            "Resize the request and response panes",
        ))
        // An expanded problems list raises the query pane's floor; the response gives
        // way for it.
        .min_first(px_to_rems(
            GRAPHQL_REQUEST_PANE_MIN_PX + (self.query_pane_min_px() - STACKED_EDITOR_MIN_PX),
        ))
        .min_second(px_to_rems(GRAPHQL_RESPONSE_PANE_MIN_PX))
        .first(request_content)
        .second(response)
        .on_resize(|fraction, _window, cx| {
            GraphQlSplit::set(
                GraphQlSplit {
                    request_response: *fraction,
                },
                cx,
            );
            let splits = workspace::PaneSplits::get(cx);
            workspace::PaneSplits::set(
                workspace::PaneSplits {
                    request_response: *fraction,
                    ..splits
                },
                cx,
            );
        })
        .into_any_element()
    }
}

/// The GraphQL request pane's floor: its chrome (about 150 px) plus the two stacked
/// editors at [`STACKED_EDITOR_MIN_PX`] with their headings. The response yields first.
const GRAPHQL_REQUEST_PANE_MIN_PX: f32 = 460.;
/// The response pane's floor while there is room, as on a REST tab.
const GRAPHQL_RESPONSE_PANE_MIN_PX: f32 = 120.;
/// Each stacked editor's floor: its heading and frame plus a text body of about 100 px.
const STACKED_EDITOR_MIN_PX: f32 = 140.;

/// The gaps around the query frame in its column.
const QUERY_COLUMN_GAPS_PX: f32 = 12.;

impl GraphQlEditor {
    /// The query pane's floor: its toolbar, four lines and the problems strip at its
    /// current height, and never less than [`STACKED_EDITOR_MIN_PX`].
    fn query_pane_min_px(&self) -> f32 {
        (TOOLBAR_HEIGHT_PX
            + QUERY_COLUMN_GAPS_PX
            + QUERY_MIN_HEIGHT_PX
            + self.problems_strip_height_px())
        .max(STACKED_EDITOR_MIN_PX)
    }
}

/// A fresh GraphQL draft, as `NewGraphQlRequest` opens it.
pub(crate) fn fresh_graphql_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from(NEW_REQUEST_NAME),
        url: String::new(),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::new(),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

/// Register `NewGraphQlRequest` and the GraphQL opener (tree and quick open).
pub fn init(cx: &mut App) {
    crate::graphql_explorer::init(cx);
    crate::graphql_diagnostics::init(cx);
    // The section's own fold key (Figma 110:8333), bound in code like the Explorer's.
    cx.bind_keys([gpui::KeyBinding::new(
        if cfg!(target_os = "macos") {
            "cmd-shift-v"
        } else {
            "ctrl-shift-v"
        },
        ToggleVariables,
        Some(REQUEST_EDITOR_CONTEXT),
    )]);
    cx.on_action(open_new_graphql_request);
    register_opener(RequestKind::GraphQl, open_graphql, cx);
}

/// `NewGraphQlRequest`: a fresh GraphQL tab with the cursor in its URL field. Deferred
/// out of the dispatch, like `new_request`'s `NewRequest`.
fn open_new_graphql_request(_: &NewGraphQlRequest, cx: &mut App) {
    let Some(window_handle) = workspace::target_window(cx) else {
        return;
    };
    cx.defer(move |cx| {
        if window_handle
            .update(cx, |_root, window, cx| {
                if let Err(error) =
                    open_graphql(Request::GraphQl(fresh_graphql_request()), window, cx)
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

/// The one key a GraphQL tab's saved draft is wrapped under. No HTTP draft is an object
/// holding only this key (it always carries `id`, `name` and `method`), and an HTTP
/// draft never parses from this wrapper.
const DRAFT_KEY: &str = "graphql_draft";

/// The item kind `workspace::Restore` rebuilds a saved GraphQL tab through (REQ-UI-02):
/// the draft [`workspace::Item::serialize_draft`] stored, under the id it was saved
/// under. Only a GraphQL draft is claimed: one wrapped under [`DRAFT_KEY`] — whatever
/// its preserved fields carry, a `method` included — or, as older builds saved it before the
/// wrapper, a bare one carrying `query` and no `method`. An HTTP tab's draft, which
/// would otherwise parse with every GraphQL field defaulted, is left to the HTTP kind.
pub fn restore_item_kind() -> ItemFactory {
    Arc::new(
        |item_id: &str, draft: Option<String>, window: &mut Window, cx: &mut App| {
            let (request, restore_binding, kept_unbound) = graphql_draft_of(draft.as_deref()?)?;
            if request.id.to_string() != item_id {
                return None;
            }
            // Set while the editor is built, so the scope wire's `observe_new` sees it.
            let editor = cx.new(|cx| GraphQlEditor {
                restore_binding,
                kept_unbound,
                ..GraphQlEditor::new(request, window, cx)
            });
            Some(Box::new(editor))
        },
    )
}

/// The GraphQL request a saved draft holds, if it is a GraphQL draft
/// ([`restore_item_kind`]), and the workspace key it was saved bound to
/// (`restore_binding`).
fn graphql_draft_of(draft: &str) -> Option<(GraphQlRequest, Option<String>, Option<KeptUnbound>)> {
    let mut fields =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(draft).ok()?;
    let kept_unbound = restore_binding::take_kept_unbound(&mut fields, DRAFT_KEY);
    if let Some((wrapped, key)) = restore_binding::unwrap(&mut fields, DRAFT_KEY) {
        return Some((serde_json::from_value(wrapped).ok()?, key, kept_unbound));
    }
    if !fields.contains_key("query") || fields.contains_key("method") {
        return None;
    }
    let request = serde_json::from_value(serde_json::Value::Object(fields)).ok()?;
    Some((request, None, None))
}

/// GraphQL's opener: the request's tab in the center pane, or the one already showing it.
fn open_graphql(request: Request, window: &mut Window, cx: &mut App) -> Result<(), OpenItemError> {
    let Request::GraphQl(graphql) = request else {
        return Err(OpenItemError::UnknownKind(request.type_tag().to_string()));
    };
    let Some(Some(workspace)) = window.root::<Workspace>() else {
        return Err(OpenItemError::NoWorkspace);
    };
    let pane = workspace.read(cx).center_pane().clone();
    let open = pane.update(cx, |pane, cx| {
        pane.activate_item_with_persistent_id(&graphql.id.to_string(), cx)
    });
    if let Some(editor) = open.and_then(|view| view.downcast::<GraphQlEditor>().ok()) {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
        return Ok(());
    }
    let editor = cx.new(|cx| GraphQlEditor::new(graphql, window, cx));
    pane.update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
    editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    Ok(())
}

#[cfg(test)]
#[path = "graphql_editor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_restore_kind_tests.rs"]
mod restore_kind_tests;

#[cfg(test)]
#[path = "graphql_restore_draft_tests.rs"]
mod restore_draft_tests;

#[cfg(test)]
#[path = "graphql_editor_alignment_tests.rs"]
mod alignment_tests;

#[cfg(test)]
#[path = "graphql_editor_placeholder_tests.rs"]
mod placeholder_tests;

#[cfg(test)]
#[path = "graphql_beautify_tests.rs"]
mod beautify_tests;

#[cfg(test)]
#[path = "graphql_editor_resize_tests.rs"]
mod resize_tests;

#[cfg(test)]
#[path = "graphql_layout_tests.rs"]
mod graphql_layout;

#[path = "graphql_subscription.rs"]
pub mod graphql_subscription;

impl VariableLineHost for GraphQlEditor {
    fn line(&self) -> &VariableLine {
        &self.variable_line
    }

    fn noticed_names(&self, cx: &App) -> Vec<String> {
        crate::unresolved_warning::noticed_names(
            self.unresolved_warning.as_ref(),
            &self.response_view,
            cx,
        )
    }

    fn line_mut(&mut self) -> &mut VariableLine {
        &mut self.variable_line
    }

    fn line_inputs(&self) -> LineInputs<'_> {
        LineInputs {
            request: Cow::Owned(http_shape(&self.draft)),
            extra: vec![&self.draft.query, &self.draft.variables],
            scopes: &self.scopes,
            sources: &self.secret_sources,
            connect: &self.workspace_connect,
        }
    }
}

#[cfg(test)]
#[path = "graphql_editor_empty_tests.rs"]
mod empty_tests;

#[cfg(test)]
#[path = "graphql_docs_button_tests.rs"]
mod docs_button_tests;

#[cfg(test)]
#[path = "graphql_variables_section_tests.rs"]
mod variables_section_tests;
