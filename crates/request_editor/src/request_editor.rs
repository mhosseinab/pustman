//! `request_editor` — the request tab (PRD REQ-HTTP-01..04): a [`RequestEditor`] item
//! holding the [`HttpRequest`] draft, with the URL bar's method picker and URL field on
//! top, the send area (`send`) under it, and the request tab strip (Params, Headers,
//! Body, Auth and Settings now; later changes append) over the tab content (`params`,
//! `headers`, `body_tab`, `auth_tab`, `settings_tab`) — the request side of
//! [`response_split`]'s resizable split, with the response
//! [`response_viewer::ResponseView`] embedded below it.
//!
//! `Decision:` the scope stops at the URL bar: `pending_send`, `inline_error` and
//! the status line are declared here and filled by the send work, so the send task
//! has exactly one home to live in (replacing it cancels the in-flight request).

mod auth_forms;
mod auth_oauth1_form;
mod auth_tab;
mod body_tab;
pub mod breadcrumb;
pub mod connect_confirm;
mod curl_paste;
pub mod disk_change;
pub mod graphql_editor;
pub mod graphql_format;
mod headers;
mod key_value_table;
pub mod literal_secret_confirm;
mod method;
pub mod network_secrets;
mod new_request;
pub mod open_item;
pub mod outside_file_confirm;
mod params;
mod read_only_wiring;
pub mod request_tabs;
mod response_split;
mod restore_binding;
pub mod save;
pub mod send;
pub mod send_menu;
pub mod session_binding;
mod settings_tab;
pub mod socketio_editor;
pub mod sse_settings;
mod unresolved_warning;
pub mod url_bar;
pub mod url_context_menu;
pub mod variable_autocomplete;
mod variable_highlight;
mod variable_hover;
pub mod variable_line;
pub mod variable_picker;
pub mod websocket_editor;
pub mod workspace_connect;

use std::sync::Arc;

use api_model::{HttpRequest, ItemId, RequestSettings};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render, SharedString,
    Subscription, Task, Window,
};
use response_viewer::ResponseView;
use ui::prelude::*;
use workspace::{Item, ItemFactory};

use auth_tab::{AuthTab, AuthTabEvent};
use body_tab::{BodyTab, BodyTabEvent};
use headers::{Headers, HeadersEvent};
use params::{Params, ParamsEvent};
use send::{InlineError, StatusLine};
use settings_tab::{SettingChange, SettingsTab, SettingsTabEvent};
use unresolved_warning::UnresolvedWarning;
use url_bar::{UrlBar, UrlBarEvent};
// Re-exported for the app's scope wire: it hands every editor its keychain
// sources and keys local values by the winning variable's scope.
pub use variable_hover::{
    EditChange, SecretSources, VariableEdit, VariableWriter, VariableWrites, scope_kind_of,
};

/// The key context the editor answers the keyboard in; `assets/keymaps/` binds
/// `request::Send`, `request::Cancel` and `request::FocusUrlBar` against it.
pub const REQUEST_EDITOR_CONTEXT: &str = "RequestEditor";

/// The test selector on the active tab's content, under the request tab strip.
pub(crate) const REQUEST_TAB_CONTENT_SELECTOR: &str = "request-tab-content";

/// The Params tab's index in the request tab strip.
const PARAMS_TAB_INDEX: usize = 0;

/// The Auth tab's index in the request tab strip (mockup order: Params, Auth, …).
const AUTH_TAB_INDEX: usize = 1;

/// The Headers tab's index in the request tab strip.
const HEADERS_TAB_INDEX: usize = 2;

/// The Body tab's index in the request tab strip.
const BODY_TAB_INDEX: usize = 3;

/// The Settings tab's index in the request tab strip.
const SETTINGS_TAB_INDEX: usize = 4;

/// Where a history entry was recorded: the installation key of the folder it was sent
/// from and the id its request had there. What the scope wire binds a tab opened from
/// it to is decided by these alone (`pustman::scope_wiring`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryOrigin {
    pub installation_key: String,
    pub recorded_id: ItemId,
}

/// What a tab opened from History carries for the scope wire, whichever editor kind
/// opens it: where the row was recorded, when it knew, and the History reason to
/// stay unbound — so an HTTP and a GraphQL tab from History get one set of binding rules
/// (`pustman::scope_wiring`) and one Connect confirm (`workspace_connect`).
pub(crate) struct OpenedFromHistory {
    pub(crate) origin: Option<HistoryOrigin>,
    pub(crate) kept_unbound: Option<workspace_connect::KeptUnbound>,
}

impl OpenedFromHistory {
    /// A tab from a History row recorded in the folder `origin` names, or — `None` —
    /// in no folder the row knows.
    pub(crate) fn new(origin: Option<HistoryOrigin>) -> Self {
        Self {
            origin,
            kept_unbound: Some(workspace_connect::KeptUnbound::History),
        }
    }
}

/// Test hook: the note a History tab shows when its GraphQL send could not be reopened
/// as GraphQL.
pub const HISTORY_NOTE_SELECTOR: &str = "request-history-note";

/// One open request: the draft the tab is editing, the URL bar that edits it, and the
/// fields the status line area below it is drawn from.
pub struct RequestEditor {
    focus_handle: FocusHandle,
    /// The request being edited — the tab's model and the source the send is built from.
    draft: HttpRequest,
    /// The request as of the last save. The dirty dot compares against it, so an edit
    /// and then its undo leave the tab clean.
    saved: HttpRequest,
    /// The "Changed on disk" bar's state while the file behind this tab changed under a
    /// dirty draft (`disk_change`, REQ-COLLAB-01).
    disk_change: Option<disk_change::DiskChange>,
    /// The disk version "Keep mine" dismissed (`disk_change`): the tab keeps its draft
    /// against it, and the bar stays down while the file still holds exactly it.
    dismissed_disk: Option<HttpRequest>,
    /// The banner's message while this tab's file is gone from disk or cannot be read
    /// (`disk_change`, #308, REQ-COLLAB-02).
    file_gone: Option<SharedString>,
    /// The watcher over this tab's workspace folder and the pump that turns its file
    /// changes into this tab's reloads and bars (`disk_change`). Dropping the tab drops
    /// the watcher and cancels the pump.
    disk_watch: Option<disk_change::DiskWatch>,
    /// Kept so this tab's watcher follows its window's workspace opens (`disk_change`).
    _disk_open_subscription: Option<Subscription>,
    url_bar: Entity<UrlBar>,
    /// The request tab strip (Params, Headers and Body; later tabs append).
    tab_bar: Entity<TabBar>,
    /// Which request tab's content shows: the [`TabBar`]'s selection index.
    active_tab: usize,
    /// The collection and folder names over this request, `None` while it has no file
    /// in the open workspace (`breadcrumb`).
    location: Option<Vec<String>>,
    /// The folder this tab's window had open at its last save: the root its file is
    /// looked up under (`save::file_in`), so two folders with the same ids never mix.
    save_root: Option<std::path::PathBuf>,
    /// The folder this request had a file in, as far as the tab knows (`save`): only a
    /// tab that had a file in its window's folder can lose it there.
    had_file_in: Option<std::path::PathBuf>,
    /// Each `{{variable}}` the request uses and what it resolves to (`variable_line`).
    /// and the active environment's name it names sources by.
    variable_line: variable_line::VariableLine,
    /// The counts and dots the tab strip shows (`request_tabs`).
    tab_badges: request_tabs::TabBadges,
    /// The Params tab: the query and path-variable tables.
    params: Entity<Params>,
    /// The Headers tab: the user's rows and the request's auto headers.
    headers: Entity<Headers>,
    /// The Body tab: the body-mode editors.
    body_tab: Entity<BodyTab>,
    /// The Auth tab: the auth-type editors.
    auth_tab: Entity<AuthTab>,
    /// The Settings tab: this request's settings overrides.
    settings_tab: Entity<SettingsTab>,
    /// The request as it was before the last cURL import — what "Undo import" restores
    /// in one step. `None` while no import can be undone.
    pre_import_request: Option<HttpRequest>,
    /// The send task: replacing it cancels the request in flight, because
    /// dropping a `Task` cancels it.
    pending_send: Option<Task<()>>,
    /// The split Send's chevron menu while it is open (`send_menu`).
    send_menu: Option<send_menu::SendMenu>,
    /// Why the last send failed, shown under the URL bar.
    inline_error: Option<InlineError>,
    /// The TLS failure whose inline display carries the "Disable verification for this
    /// request" offer (REQ-HTTP-10). The offer renders only while this is the error on
    /// display: `curl_paste`'s import error replaces `inline_error` outside a send and
    /// must never show it (`send`'s `render_inline_error`).
    tls_offer_error: Option<InlineError>,
    /// The pre-send unresolved-variable warning bar's state (REQ-VAR-07): [`Some`] while
    /// the bar lists names a send would use without a value (`unresolved_warning`).
    unresolved_warning: Option<UnresolvedWarning>,
    /// Body files a send stopped on, waiting for the user's confirmation
    /// (`outside_file_confirm`); empty while nothing is asked.
    outside_files: Vec<std::path::PathBuf>,
    /// Why the last send went out without the credentials its auth was configured for —
    /// incomplete or unsupported (REQ-HTTP-06) — shown under the URL row (`send`).
    auth_warning: Option<String>,
    /// What the status line shows for the last response.
    status_line: Option<StatusLine>,
    /// The response region below the request panes: the entity a send's result
    /// is handed to (`send`'s `finish_send`).
    response_view: Entity<ResponseView>,
    /// The split handle's own focus target — a tab stop whose Up and Down resize the
    /// split (`response_split`).
    split_focus: FocusHandle,
    /// Redraws the editor when the shared [`workspace::PaneSplits`] move — a drag in
    /// another tab, or a restored layout (`response_split`).
    _pane_splits_subscription: Subscription,
    /// The scopes every field highlights its `{{variables}}` against (REQ-VAR-03);
    /// `variable_highlight` owns the API around it (`set_scopes`), shared with the
    /// field modules as an `Arc` because `ScopeStack` is not `Clone`.
    scopes: std::sync::Arc<variables::ScopeStack>,
    /// Where the send's secret values come from (`variable_hover`'s [`SecretSources`]):
    /// the store `http_engine::SendInput` reads and the one door to a secret's keychain
    /// key. The default reads nothing, which is the behaviour; `set_secret_sources`
    /// fills it — and the hover's own copy — when the secret stores are wired.
    secret_sources: SecretSources,
    /// Where this tab came from when History opened it ([`RequestEditor::from_history`]);
    /// `None` for every other tab.
    history_origin: Option<HistoryOrigin>,
    /// Whether History opened this tab ([`Self::is_from_history`]).
    opened_from_history: bool,
    /// The installation key of the folder this tab is bound to, which every send
    /// records in its history row; `None` while it is bound to none. Set by the scope
    /// wire beside the scopes (`bind_installation_key`).
    installation_key: Option<String>,
    /// The installation key of the workspace this tab comes back bound to after a
    /// restart (`restore_binding`): read from its saved draft, and set by the scope wire
    /// once it binds the tab with the keychain.
    restore_binding: Option<String>,
    /// What the open workspace means for this tab while the wire leaves it unbound: the
    /// notice under the URL row and its Connect (`workspace_connect`).
    workspace_connect: workspace_connect::WorkspaceConnect,
    /// Why the wire keeps this tab unbound, once it does — sticky, and saved with the
    /// draft (`workspace_connect`).
    kept_unbound: Option<workspace_connect::KeptUnbound>,
    /// Why this tab, opened from History, is not the kind of tab its row was sent from
    /// ([`Self::set_history_note`]); shown until dismissed.
    history_note: Option<SharedString>,
    _url_bar_subscription: Subscription,
    _params_subscription: Subscription,
    _headers_subscription: Subscription,
    _body_tab_subscription: Subscription,
    _auth_tab_subscription: Subscription,
    _settings_tab_subscription: Subscription,
    _tab_bar_subscription: Subscription,
    /// Cancels this tab's in-flight send when the tab is released (closed): a send left
    /// running would still write its history row, but its Console entry — written by this
    /// tab when the response lands — could never appear.
    _release_subscription: Subscription,
}

/// The request-derived children of a [`RequestEditor`] — the URL bar and the Params,
/// Headers, Body and Auth tabs — with the subscriptions that wire their events back to
/// the editor. [`RequestEditor::new`] and `curl_paste`'s `replace_request` build them
/// through one shared path, so a rebuild cannot drift from the original
/// construction. The Settings tab is not among them: it mirrors the draft and re-seeds
/// itself whenever its tab is activated (`on_tab_bar_event`).
struct RequestFields {
    url_bar: Entity<UrlBar>,
    params: Entity<Params>,
    headers: Entity<Headers>,
    body_tab: Entity<BodyTab>,
    auth_tab: Entity<AuthTab>,
    _url_bar_subscription: Subscription,
    _params_subscription: Subscription,
    _headers_subscription: Subscription,
    _body_tab_subscription: Subscription,
    _auth_tab_subscription: Subscription,
}

impl RequestFields {
    /// Put these fields in `editor`, dropping whatever was there — the old children
    /// and their subscriptions go together. The new Auth tab gets the editor's
    /// installation key again, so its OAuth 2.0 token status, Clear and Get token keep
    /// naming the workspace the tab's sends do.
    fn install(self, editor: &mut RequestEditor, cx: &mut Context<RequestEditor>) {
        editor.url_bar = self.url_bar;
        editor.params = self.params;
        editor.headers = self.headers;
        editor.body_tab = self.body_tab;
        editor.auth_tab = self.auth_tab;
        editor._url_bar_subscription = self._url_bar_subscription;
        editor._params_subscription = self._params_subscription;
        editor._headers_subscription = self._headers_subscription;
        editor._body_tab_subscription = self._body_tab_subscription;
        editor._auth_tab_subscription = self._auth_tab_subscription;
        editor.bind_installation_key(editor.installation_key.clone(), cx);
        let environment_name = editor.variable_line.environment_name().map(str::to_string);
        editor
            .auth_tab
            .update(cx, |tab, cx| tab.set_environment_name(environment_name, cx));
        let workspace_connect = editor.workspace_connect.clone();
        editor.auth_tab.update(cx, |tab, cx| {
            tab.set_workspace_connect(workspace_connect, cx)
        });
    }
}

impl RequestEditor {
    /// Build every request-derived field from `request`, each wired to its handler.
    fn build_request_fields(
        request: &HttpRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RequestFields {
        let url_bar =
            cx.new(|cx| UrlBar::new(request.method.clone(), request.url.clone(), window, cx));
        let _url_bar_subscription = cx.subscribe_in(&url_bar, window, Self::on_url_bar_event);
        let params = cx.new(|cx| Params::new(request, url_bar.clone(), window, cx));
        let _params_subscription = cx.subscribe_in(&params, window, Self::on_params_event);
        let headers = cx.new(|cx| Headers::new(request, window, cx));
        let _headers_subscription = cx.subscribe_in(&headers, window, Self::on_headers_event);
        let body_tab = cx.new(|cx| BodyTab::new(request, window, cx));
        let _body_tab_subscription = cx.subscribe_in(&body_tab, window, Self::on_body_tab_event);
        let auth_tab = cx.new(|cx| AuthTab::new(request, window, cx));
        let _auth_tab_subscription = cx.subscribe_in(&auth_tab, window, Self::on_auth_tab_event);
        RequestFields {
            url_bar,
            params,
            headers,
            body_tab,
            auth_tab,
            _url_bar_subscription,
            _params_subscription,
            _headers_subscription,
            _body_tab_subscription,
            _auth_tab_subscription,
        }
    }

    /// An editor for `request`, with its method and URL already in the bar. The request
    /// starts clean: it is dirty once the bar applies an edit.
    pub fn new(request: HttpRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let RequestFields {
            url_bar,
            params,
            headers,
            body_tab,
            auth_tab,
            _url_bar_subscription,
            _params_subscription,
            _headers_subscription,
            _body_tab_subscription,
            _auth_tab_subscription,
        } = Self::build_request_fields(&request, window, cx);
        // A request the app has seen a file for in this window's folder was read from it.
        let had_file_in = save::file_in(&request.id, save::window_root(window, cx).as_deref(), cx)
            .map(|file| file.root);
        let settings_tab = cx.new(|cx| SettingsTab::new(&request, window, cx));
        let settings_tab_subscription =
            cx.subscribe_in(&settings_tab, window, Self::on_settings_tab_event);
        let tab_bar = cx.new(|cx| TabBar::new(cx).section());
        let tab_badges = request_tabs::TabBadges::of(&request);
        tab_bar.update(cx, |bar, cx| {
            bar.set_tabs(request_tabs::request_tabs(tab_badges), cx)
        });
        let tab_bar_subscription = cx.subscribe_in(&tab_bar, window, Self::on_tab_bar_event);
        let send_owner = http_engine::SendOwner::from(cx.entity_id());
        let release_subscription =
            cx.on_release(move |editor, cx| send::cancel_send_on_release(send_owner, editor, cx));
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            saved: request.clone(),
            draft: request,
            disk_change: None,
            dismissed_disk: None,
            file_gone: None,
            disk_watch: None,
            _disk_open_subscription: None,
            url_bar,
            tab_bar,
            active_tab: PARAMS_TAB_INDEX,
            tab_badges,
            variable_line: variable_line::VariableLine::default(),
            location: None,
            save_root: None,
            had_file_in,
            params,
            headers,
            body_tab,
            auth_tab,
            settings_tab,
            pre_import_request: None,
            pending_send: None,
            send_menu: None,
            inline_error: None,
            tls_offer_error: None,
            unresolved_warning: None,
            outside_files: Vec::new(),
            auth_warning: None,
            status_line: None,
            response_view: cx.new(ResponseView::new),
            split_focus: cx.focus_handle().tab_stop(true),
            _pane_splits_subscription: cx
                .observe_global::<workspace::PaneSplits>(|_editor, cx| cx.notify()),
            scopes: std::sync::Arc::new(variables::ScopeStack::new()),
            secret_sources: SecretSources::default(),
            history_origin: None,
            installation_key: None,
            opened_from_history: false,
            restore_binding: None,
            workspace_connect: workspace_connect::WorkspaceConnect::None,
            kept_unbound: None,
            history_note: None,
            _url_bar_subscription,
            _params_subscription,
            _headers_subscription,
            _body_tab_subscription,
            _auth_tab_subscription,
            _settings_tab_subscription: settings_tab_subscription,
            _tab_bar_subscription: tab_bar_subscription,
            _release_subscription: release_subscription,
        }
    }

    /// A tab opened from History (REQ-HIST-02): `request` under a fresh id, remembering
    /// `origin`, the folder and request id it was recorded under. `Decision:` the origin
    /// is set while the editor is built, so the scope wire's `observe_new` already sees
    /// it; what the wire binds such a tab to is its rule (`pustman::scope_wiring`).
    pub fn from_history(
        request: HttpRequest,
        origin: HistoryOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::opened_from_history(request, OpenedFromHistory::new(Some(origin)), window, cx)
    }

    /// A tab opened from a History row that recorded no folder (REQ-HIST-02): its origin
    /// is unknown, so the wire never binds it on its own; History asks the user to
    /// connect it through the confirm (`workspace_connect`).
    pub fn from_unkeyed_history(
        request: HttpRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::opened_from_history(request, OpenedFromHistory::new(None), window, cx)
    }

    fn opened_from_history(
        request: HttpRequest,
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

    /// Whether History opened this tab in this session, keyed or not; a tab restored
    /// from a saved draft never is.
    pub fn is_from_history(&self) -> bool {
        self.opened_from_history
    }

    /// Say, in this tab, why it is not the kind of tab its History row was sent from
    /// (a GraphQL send whose body could not be read back opens as HTTP). The
    /// note stays until the user dismisses it.
    pub fn set_history_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.history_note = Some(note.into());
        cx.notify();
    }

    /// The note [`Self::set_history_note`] put up, while it shows.
    pub fn history_note(&self) -> Option<&SharedString> {
        self.history_note.as_ref()
    }

    fn render_history_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let note = self.history_note.clone()?;
        let editor = cx.entity().downgrade();
        Some(
            div()
                .debug_selector(|| HISTORY_NOTE_SELECTOR.to_owned())
                .child(
                    Banner::new(HISTORY_NOTE_SELECTOR, note)
                        .severity(Severity::Warning)
                        .action("Dismiss", move |_, _, cx| {
                            if let Some(editor) = editor.upgrade() {
                                editor.update(cx, |editor, cx| {
                                    editor.history_note = None;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .into_any_element(),
        )
    }

    /// The installation key of the folder this tab is bound to (`None`: none), which
    /// its sends record in history. Only through [`Self::bind_installation_key`], which
    /// gives the Auth tab the same key.
    pub(crate) fn set_installation_key(&mut self, installation_key: Option<String>) {
        self.installation_key = installation_key;
    }

    /// The installation key this tab's sends record ([`Self::set_installation_key`]).
    pub fn installation_key(&self) -> Option<&str> {
        self.installation_key.as_deref()
    }

    /// The installation key of the workspace this tab is restored bound to
    /// (`restore_binding`); `None` for a tab never bound with the keychain.
    pub fn restore_binding(&self) -> Option<&str> {
        self.restore_binding.as_deref()
    }

    /// Remember `workspace_key` as the workspace this tab comes back bound to after a
    /// restart (`restore_binding`). The scope wire calls it once it binds the tab with
    /// the keychain; a tab keeps the one workspace it was bound to, so nothing clears it.
    pub fn set_restore_binding(&mut self, workspace_key: String) {
        self.restore_binding = Some(workspace_key);
    }

    /// The request this tab is editing.
    pub fn draft(&self) -> &HttpRequest {
        &self.draft
    }

    /// The URL bar this tab edits its method and URL through.
    pub fn url_bar(&self) -> &Entity<UrlBar> {
        &self.url_bar
    }

    /// The Params tab.
    pub fn params(&self) -> &Entity<Params> {
        &self.params
    }

    /// The Headers tab.
    pub fn headers(&self) -> &Entity<Headers> {
        &self.headers
    }

    /// The Body tab.
    pub fn body_tab(&self) -> &Entity<BodyTab> {
        &self.body_tab
    }

    /// The Auth tab.
    pub fn auth_tab(&self) -> &Entity<AuthTab> {
        &self.auth_tab
    }

    /// The Settings tab.
    pub fn settings_tab(&self) -> &Entity<SettingsTab> {
        &self.settings_tab
    }

    /// The response view embedded below the request panes — where a send's
    /// result is shown.
    pub fn response_view(&self) -> &Entity<ResponseView> {
        &self.response_view
    }

    /// Move focus to the URL field — `request::FocusUrlBar` (Ctrl-L / Cmd-L).
    pub fn focus_url_bar(&self, window: &mut Window, cx: &mut App) {
        self.url_bar.update(cx, |bar, cx| bar.focus_url(window, cx));
    }

    /// The bar applied an edit, so the draft follows it and the tab may turn dirty.
    /// The URL change is handed to the Params tab, which keeps its query table in step
    /// — the one handler for the bar's events, never a second subscription.
    fn on_url_bar_event(
        &mut self,
        _url_bar: &Entity<UrlBar>,
        event: &UrlBarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            UrlBarEvent::UrlChanged => {
                let url = self.url_bar.read(cx).url(cx);
                self.params.update(cx, |params, cx| {
                    params.url_changed(&url, window, cx);
                });
                self.auth_tab
                    .update(cx, |tab, cx| tab.set_request_url(&url, cx));
                self.draft.url = url;
            }
            UrlBarEvent::MethodChanged(method) => self.draft.method = method.clone(),
        }
        self.refresh_auto_headers(cx);
        self.recheck_unresolved(cx);
        cx.notify();
    }

    /// The request tab strip moved or activated a tab: its selection decides which
    /// tab's content shows. The bar stamps the tabs' active state itself.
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
        if index == SETTINGS_TAB_INDEX {
            // The Settings tab mirrors the draft's settings and nothing else writes to
            // it: a cURL import or undo replaces the whole request without re-seeding
            // this tab (`curl_paste` keeps its own state), so it re-reads the
            // draft whenever the user comes back to it.
            self.settings_tab
                .update(cx, |tab, cx| tab.reseed(&self.draft, cx));
        }
        if self.active_tab != index {
            self.active_tab = index;
            cx.notify();
        }
    }

    /// A table in the Headers tab changed: the draft's header rows follow it, the
    /// tab's disabled-auto-header list reaches the draft's settings (REQ-HTTP-03), and
    /// the auto headers recompute (a user header of the same name suppresses an auto
    /// one).
    fn on_headers_event(
        &mut self,
        _headers: &Entity<Headers>,
        event: &HeadersEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            HeadersEvent::RowsChanged => {
                self.draft.headers = self.headers.read(cx).rows(cx);
                self.copy_disabled_auto_headers_to_draft(cx);
            }
        }
        self.refresh_auto_headers(cx);
        self.recheck_unresolved(cx);
        cx.notify();
    }

    /// The Headers tab's disabled-auto-header list is the new truth for the draft's
    /// (REQ-HTTP-03) — the one place the copy happens. Only that list comes from the
    /// tab; every other [`RequestSettings`] field keeps whatever the draft carries. A
    /// settings that overrides nothing is stored as `None` (which is what `None`
    /// means: inherit the global settings), so a switch flipped off and on again
    /// leaves the request — and the workspace format — exactly as it was.
    fn copy_disabled_auto_headers_to_draft(&mut self, cx: &App) {
        let disabled = self
            .headers
            .read(cx)
            .draft_settings()
            .disabled_auto_headers
            .clone();
        let mut settings = self.draft.settings.take().unwrap_or_default();
        settings.disabled_auto_headers = disabled;
        self.draft.settings = if settings == RequestSettings::default() {
            None
        } else {
            Some(settings)
        };
    }

    /// The draft changed: the auto-header list follows it. Recomputed on every
    /// edit — never in `render`.
    fn refresh_auto_headers(&mut self, cx: &mut Context<Self>) {
        self.headers
            .update(cx, |headers, cx| headers.draft_changed(&self.draft, cx));
    }

    /// A table in the Params tab changed: the draft's key/value rows follow it.
    fn on_params_event(
        &mut self,
        _params: &Entity<Params>,
        event: &ParamsEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            ParamsEvent::RowsChanged => {
                self.draft.params = self.params.read(cx).query_rows(cx);
                self.draft.path_variables = self.params.read(cx).path_rows(cx);
            }
        }
        self.refresh_auto_headers(cx);
        self.recheck_unresolved(cx);
        cx.notify();
    }

    /// A control in the Settings tab changed one override: write that change into the
    /// draft's settings (REQ-HTTP-09) — the one place they are written from this tab.
    /// `disabled_auto_headers` and `extra` are fields the tab does not own and come
    /// through untouched, and a settings that overrides nothing is stored as `None`
    /// (the `copy_disabled_auto_headers_to_draft` rule), so a setting flipped away
    /// from and back to its default leaves the request exactly as it was.
    fn apply_setting_change(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        let mut settings = self.draft.settings.take().unwrap_or_default();
        change.apply(&mut settings);
        self.draft.settings = (settings != RequestSettings::default()).then_some(settings);
        cx.notify();
    }

    /// The Settings tab changed: its one changed override reaches the draft (the
    /// event carries it, so an edit of one field never touches another).
    fn on_settings_tab_event(
        &mut self,
        _settings_tab: &Entity<SettingsTab>,
        event: &SettingsTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            SettingsTabEvent::SettingChanged(change) => self.apply_setting_change(*change, cx),
        }
    }

    /// The Body tab changed: the draft's body follows it (REQ-HTTP-04) — the one
    /// place the body is written — and the auto headers recompute, because the body's
    /// mode decides its Content-Type. A cURL import rebuilds this tab from the
    /// imported request (`curl_paste`'s `replace_request`), so the next body edit
    /// extends the imported body instead of overwriting it with stale state.
    fn on_body_tab_event(
        &mut self,
        _body_tab: &Entity<BodyTab>,
        event: &BodyTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            BodyTabEvent::BodyChanged => self.draft.body = self.body_tab.read(cx).body(cx),
        }
        self.refresh_auto_headers(cx);
        self.recheck_unresolved(cx);
        cx.notify();
    }

    /// The Auth tab changed: the draft's auth follows it (REQ-HTTP-06) — the one
    /// place the auth is written — and the auto headers recompute, because the
    /// applied auth adds headers the send pipeline generates.
    fn on_auth_tab_event(
        &mut self,
        _auth_tab: &Entity<AuthTab>,
        event: &AuthTabEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_stale_error();
        match event {
            AuthTabEvent::AuthChanged => self.draft.auth = self.auth_tab.read(cx).auth(),
            AuthTabEvent::OAuth2Token(request) => {
                return self.on_oauth2_token_request(*request, cx);
            }
        }
        self.refresh_auto_headers(cx);
        self.recheck_unresolved(cx);
        cx.notify();
    }
}

impl Focusable for RequestEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for RequestEditor {
    fn tab_title(&self, _cx: &App) -> SharedString {
        self.draft.name.clone().into()
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        self.draft != self.saved
    }

    /// The draft as its own [`serde_json`] document — the one serialization of the
    /// request there is, so a restored tab cannot drift from the model — wrapped with
    /// the workspace it is bound to when it is (`restore_binding`).
    fn serialize_draft(&self, _cx: &App) -> Option<String> {
        match (self.restore_binding.as_deref(), self.kept_unbound) {
            (None, None) => match serde_json::to_string(&self.draft) {
                Ok(draft) => Some(draft),
                Err(error) => {
                    // Without a draft the tab is restored as a missing item; the log says
                    // why. The error names the field that failed, never its value.
                    log::error!("the request tab's draft could not be serialized: {error}");
                    None
                }
            },
            (key, kept_unbound) => restore_binding::wrap_marked(
                restore_binding::HTTP_DRAFT_FIELD,
                &self.draft,
                key,
                kept_unbound,
            ),
        }
    }

    /// The request's id: this tab's identity across restarts, so the tab comes back
    /// under the id its draft was saved under ([`restore_item_kind`], REQ-UI-02).
    fn persistent_id(&self, _cx: &App) -> Option<SharedString> {
        Some(self.draft.id.to_string().into())
    }

    /// Quick open's row for this tab: the kind badge and the URL that tells same-named
    /// drafts apart (REQ-UI-05).
    fn search_summary(&self, _cx: &App) -> Option<workspace::SearchSummary> {
        Some(workspace::SearchSummary {
            badge: SharedString::from(self.draft.method.as_str().to_owned()),
            url: self.draft.url.clone().into(),
        })
    }
}

/// The item kind [`workspace::Restore`] rebuilds request tabs from (PRD REQ-UI-02,
/// issue #103): `pustman` registers it on the restore wire, so a request tab that was
/// open when a launch closed comes back as a request tab — not as the missing-items
/// toast a restore with no kind shows.
///
/// `Decision:` the persisted draft is the request's own [`serde_json`] document — the
/// exact value [`Item::serialize_draft`] writes, so there is one serialization and no
/// second draft format to keep in step — wrapped with its workspace's key for a bound
/// tab (`restore_binding`). A draft that is missing, unreadable, or not the request this
/// id names is not claimed; `Restore` reports it as a missing item.
pub fn restore_item_kind() -> ItemFactory {
    Arc::new(
        |item_id: &str, draft: Option<String>, window: &mut Window, cx: &mut App| {
            let (request, restore_binding, kept_unbound) = http_draft_of(draft.as_deref()?)?;
            if request.id.to_string() != item_id {
                return None;
            }
            // Set while the editor is built, so the scope wire's `observe_new` sees it.
            let editor = cx.new(|cx| RequestEditor {
                restore_binding,
                kept_unbound,
                ..RequestEditor::new(request, window, cx)
            });
            Some(Box::new(editor))
        },
    )
}

/// The HTTP request a saved draft holds and the workspace key it was saved bound to: a
/// bound tab's wrapper ([`restore_binding`]), or the bare request document.
fn http_draft_of(
    draft: &str,
) -> Option<(
    HttpRequest,
    Option<String>,
    Option<workspace_connect::KeptUnbound>,
)> {
    let mut fields =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(draft).ok()?;
    let kept_unbound =
        restore_binding::take_kept_unbound(&mut fields, restore_binding::HTTP_DRAFT_FIELD);
    if let Some((wrapped, key)) =
        restore_binding::unwrap(&mut fields, restore_binding::HTTP_DRAFT_FIELD)
    {
        return Some((serde_json::from_value(wrapped).ok()?, key, kept_unbound));
    }
    let request = serde_json::from_value(serde_json::Value::Object(fields)).ok()?;
    Some((request, None, None))
}

impl Render for RequestEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The request side of the split: the URL bar and the tabs under it.
        let request_content = v_flex()
            .size_full()
            .min_w_0()
            .px(DynamicSpacing::Base12.rems(cx))
            .pt(DynamicSpacing::Base12.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            // The changed-on-disk bar and its file-gone banner, above everything else
            // in the tab: they are about the tab's content as a whole (`disk_change`).
            .children(self.render_file_gone(cx))
            .children(self.render_disk_change(cx))
            // The pre-send unresolved-variable warning bar, above the URL bar
            // (REQ-VAR-07).
            .children(self.render_unresolved_warning(cx))
            // A send stopped on a body file outside the workspace (`outside_file_confirm`).
            .children(self.render_outside_files(cx))
            // Why this History tab is not the kind it was sent as.
            .children(self.render_history_note(cx))
            // Where the request lives, with Save and Copy as cURL (`breadcrumb`).
            .child(self.render_breadcrumb(cx))
            // The URL bar, wrapped: the cURL paste is captured on this wrapper, which
            // is on the dispatch path exactly while the URL bar has focus (`curl_paste`).
            // Send ends the URL row; the URL bar's own errors stay under its field.
            .child(
                h_flex()
                    .items_start()
                    .gap(DynamicSpacing::Base08.rems(cx))
                    .min_w_0()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(DynamicSpacing::Base02.rems(cx))
                            .capture_action::<text_input::input::Paste>(
                                cx.listener(Self::handle_paste_curl),
                            )
                            .child(self.url_bar.clone())
                            // Under the field, so Tab reaches Undo before Send.
                            .children(self.render_import_undo(cx)),
                    )
                    .child(self.render_send_controls(cx)),
            )
            // Under the URL row, where the send happened: the inline failure.
            .children(self.render_send_error(cx))
            // And the hint when that send went out without its credentials.
            .children(self.render_auth_warning(cx))
            // Why this tab resolves nothing while a workspace is open, and its Connect
            // (`workspace_connect`).
            .children(self.render_workspace_connect(cx))
            // The request tab strip over the tab content: the selection decides which
            // tab's content shows below.
            .child(self.render_tab_strip(cx))
            // Where each `{{variable}}` resolves from (`variable_line`), between the strip
            // and the tab's table: always on screen, never under a tall table.
            .when(self.active_tab != SETTINGS_TAB_INDEX, |this| {
                this.children(self.render_variable_line(cx))
            })
            .child(
                v_flex()
                    .debug_selector(|| REQUEST_TAB_CONTENT_SELECTOR.to_owned())
                    .pb(DynamicSpacing::Base08.rems(cx))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .map(|this| {
                        // Compare's side-by-side field diff takes the content region
                        // while it is open (`disk_change`).
                        if let Some(compare) = self.render_compare(cx) {
                            this.child(compare)
                        } else {
                            let tab: gpui::AnyView = match self.active_tab {
                                HEADERS_TAB_INDEX => self.headers.clone().into(),
                                BODY_TAB_INDEX => self.body_tab.clone().into(),
                                AUTH_TAB_INDEX => self.auth_tab.clone().into(),
                                SETTINGS_TAB_INDEX => self.settings_tab.clone().into(),
                                _ => self.params.clone().into(),
                            };
                            this.child(tab)
                        }
                    }),
            )
            .into_any_element();
        v_flex()
            .id(ElementId::from(&self.focus_handle))
            .key_context(REQUEST_EDITOR_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::handle_send))
            .on_action(cx.listener(Self::handle_cancel))
            .on_action(cx.listener(Self::handle_copy_as_curl))
            .size_full()
            .min_w_0()
            // The resizable split: the request content above, the embedded response
            // view below (`response_split`).
            .child(self.render_response_split(request_content, cx))
    }
}

/// A section title inside a request tab ("Query Params", "Headers"): the design
/// system's section-title style — [`LabelSize::Large`] (the design reference's 16/24 section titles,
/// `docs/design/design_system.md`) in the primary text colour —
/// so it stands one step above the 12 px column headers instead of looking like one
///. One implementation for every tab (DRY).
pub(crate) fn section_title(title: &'static str, selector: &'static str) -> impl IntoElement {
    div().debug_selector(|| String::from(selector)).child(
        Label::new(SharedString::new_static(title))
            .size(LabelSize::Large)
            // Explicit: a tab view sets no text colour of its own to inherit.
            .color(Color::Default),
    )
}

/// Wire the request editor into the app: the app-level handlers behind
/// `workspace::NewRequest` and `request::FocusUrlBar` (`new_request`), and the
/// `workspace::Save` handler that writes the active request to its file (`save`).
pub fn init(cx: &mut App) {
    new_request::init(cx);
    read_only_wiring::init(cx);
    save::init(cx);
    disk_change::init(cx);
    breadcrumb::init(cx);
    network_secrets::init(cx);
    graphql_editor::init(cx);
    variable_picker::init(cx);
    websocket_editor::init(cx);
    socketio_editor::init(cx);
    grpc_editor::init(cx);
}

#[cfg(test)]
#[path = "request_editor_auto_header_tests.rs"]
mod auto_header_tests;

#[cfg(test)]
#[path = "request_editor_curl_reseed_tests.rs"]
mod curl_reseed_tests;

#[cfg(test)]
#[path = "request_editor_edit_tests.rs"]
mod edit_tests;

#[cfg(test)]
#[path = "layout_fixes_tests.rs"]
mod layout_fixes_tests;

#[cfg(test)]
#[path = "editor_layout_polish_tests.rs"]
mod editor_layout_polish_tests;

#[cfg(test)]
#[path = "section_title_tests.rs"]
mod section_title_tests;

#[cfg(test)]
#[path = "save_order_tests.rs"]
mod save_order_tests;

// Wired here, not from `save.rs`, so the pinned `save::` filter keeps its count.
#[cfg(test)]
#[path = "save_stale_tests.rs"]
mod save_stale_tests;

#[cfg(test)]
#[path = "file_follow_tests.rs"]
mod file_follow_tests;

#[cfg(test)]
#[path = "disk_change_fix_tests.rs"]
mod disk_change_fix_tests;

/// The Auth tab's OAuth 2.0 form and its token flow.
mod oauth2_form;

#[cfg(test)]
#[path = "graphql_flow_tests.rs"]
mod graphql_flow_tests;

pub mod saved_messages;
pub mod session_history;
pub mod session_recording;

#[cfg(test)]
#[path = "completion_popover_tests.rs"]
mod completion_popover;

/// The GraphQL query editor's schema: fetch, cache, completion and hover.
pub mod graphql_schema_bar;

#[cfg(test)]
#[path = "completion_popover_anchor_tests.rs"]
mod completion_popover_anchor;

#[cfg(test)]
#[path = "graphql_schema_url_change_tests.rs"]
mod graphql_schema_url_change;

pub mod graphql_diagnostics;

/// The GraphQL schema Explorer beside the query editor.
pub mod graphql_explorer;

#[cfg(test)]
mod graphql_redesign_test_support;
pub mod grpc_editor;

/// The GraphQL Docs column for the Explorer's selection.
pub mod graphql_docs;

/// The Explorer's checkbox query builder.
pub mod graphql_builder_view;

#[cfg(test)]
#[path = "graphql_builder_value_tests.rs"]
mod graphql_builder_value_tests;

pub mod protocol_drafts;
/// The Socket.IO v2 / v3 / v4 picker.
pub mod socketio_version_picker;
// The gRPC editor's transport setting.
pub mod grpc_transport;
