//! The Auth tab's OAuth 2.0 form (REQ-HTTP-07): the grant picker, the grant's URLs,
//! client, scope and PKCE, "Get new access token", and the stored token's status — its
//! type and expiry only, never the token.
//!
//! "Get new access token" runs through `HttpClient::obtain_oauth2_token` with the very
//! inputs a send of this tab gets (the draft, its auth parents, the scopes and the secret
//! sources), so the token is requested on the app's network and saved under the key, in
//! the keychain and through the registry the next send reads. The flow
//! is a stored task: a browser grant opens the authorize URL with `cx.open_url` and the
//! form shows that it waits for the browser; Cancel drops the task, which closes the
//! loopback listener. A failure shows inline under the button as the engine words it
//! (`ObtainError::user_message`), never its `Debug`.
//!
//! "Sent to" names the token URL's host — where the client secret, the password and the
//! code go — and "Sign-in at" the authorize URL's, resolved against the scopes the obtain
//! path uses through `auth_forms`' own resolution (the JWT form's "Sent to"): an imported
//! `{{idp}}/token` never hides where the user's secret is sent. A URL that resolves
//! through a secret variable says so instead of naming a host.
//!
//! The status line reads the registry's `TokenStatus` — token type and `expires_at` —
//! for this request and grant at render time, so a refresh by a send shows too. "Clear
//! token" asks first, then deletes the keychain entry on a background task. It is enabled
//! whenever a token could be stored (the editor is bound to a workspace), so a token kept
//! from an earlier run can be deleted before any send loaded it. Obtain, status and clear
//! all use the bound workspace's key, the one the tab's sends carry.
//!
//! `Decision:` the client secret and the password grant's password are credentials:
//! masked by default with a reveal toggle inside the field's frame, the `auth_forms`
//! twin-input approach. Its helpers are private to `auth_forms` (outside this module's
//! files), so the small twin-and-toggle state is repeated here over the shared
//! `framed_input`, `form_row` and `make_input`.
//!
//! `Decision:` the form edits the fields a grant needs and keeps every other field of
//! the auth as imported (audience, client authentication, `token_ref`, `extra`). The
//! fields of a grant left behind (its authorize URL, PKCE, username and password) are
//! kept across grant switches, the `auth_tab` rule for auth types.
//!
//! `Decision:` the status is what this run of the app knows: a token obtained or
//! refreshed through this client. A token stored in an earlier run shows "No token"
//! until a send loads it — reading the keychain to render a line would prompt for it.

use std::sync::Arc;

use api_model::{ItemId, OAuth2Auth, OAuth2Grant};
use futures::channel::oneshot;
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, IntoElement,
    ParentElement, Role, SharedString, Subscription, Task, Window,
};
use http_engine::SendInput;
use http_engine::oauth2_tokens::{ObtainError, TokenStatus};
use secrets::{SecretError, SecretStore};
use text_input::{TextInput, TextInputEvent};
use time::OffsetDateTime;
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use variables::ScopeStack;

use crate::RequestEditor;
use crate::auth_forms::{TargetHost, render_sent_to, target_host};
use crate::auth_tab::{
    AuthTab, AuthTabEvent, CONTROL_HEIGHT_PX, form_row, framed_input, make_input, wrapping,
};
use crate::send::RequestClient;
use crate::variable_highlight;

/// Why neither "Get new access token" nor "Clear token" can run.
const CLIENT_UNAVAILABLE: &str =
    "Pustman's HTTP client is not available. Restart the app, then try again.";

/// Test hook: the token status line.
pub const OAUTH2_STATUS_SELECTOR: &str = "auth-oauth2-status";

/// Test hook: the inline error under "Get new access token".
pub const OAUTH2_ERROR_SELECTOR: &str = "auth-oauth2-error";

/// Test hook: the progress line while a token is being obtained.
pub const OAUTH2_PROGRESS_SELECTOR: &str = "auth-oauth2-progress";

/// Test hook: the "Delete this request's … token?" line above its buttons.
pub const OAUTH2_CONFIRM_CLEAR_SELECTOR: &str = "auth-oauth2-confirm-clear-message";

/// What the Auth tab asks its editor to do with the OAuth 2.0 token: both need the
/// editor's send inputs and keychain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuth2TokenRequest {
    /// Run the grant and store the token.
    Obtain,
    /// Delete the stored token (already confirmed).
    Clear,
}

/// The grants, as the picker names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantKind {
    AuthorizationCode,
    ClientCredentials,
    Password,
    Implicit,
}

impl GrantKind {
    /// The grants in picker order: the recommended one first, the legacy one last.
    pub const ALL: [GrantKind; 4] = [
        GrantKind::AuthorizationCode,
        GrantKind::ClientCredentials,
        GrantKind::Password,
        GrantKind::Implicit,
    ];

    /// The grant's name in the picker and on its button.
    pub fn label(self) -> &'static str {
        match self {
            GrantKind::AuthorizationCode => "Authorization code",
            GrantKind::ClientCredentials => "Client credentials",
            GrantKind::Password => "Password",
            GrantKind::Implicit => "Implicit (legacy)",
        }
    }

    fn of(grant: &OAuth2Grant) -> Self {
        match grant {
            OAuth2Grant::AuthorizationCode { .. } => GrantKind::AuthorizationCode,
            OAuth2Grant::ClientCredentials => GrantKind::ClientCredentials,
            OAuth2Grant::Password { .. } => GrantKind::Password,
            OAuth2Grant::Implicit { .. } => GrantKind::Implicit,
        }
    }

    /// Whether the grant signs in through the system browser.
    fn is_browser(self) -> bool {
        matches!(self, GrantKind::AuthorizationCode | GrantKind::Implicit)
    }

    /// The fields the grant uses, in form order.
    fn fields(self) -> &'static [OAuth2FieldId] {
        use OAuth2FieldId::*;
        match self {
            GrantKind::AuthorizationCode => &[AuthUrl, TokenUrl, ClientId, ClientSecret, Scope],
            GrantKind::ClientCredentials => &[TokenUrl, ClientId, ClientSecret, Scope],
            GrantKind::Password => &[TokenUrl, ClientId, ClientSecret, Username, Password, Scope],
            GrantKind::Implicit => &[AuthUrl, ClientId, Scope],
        }
    }
}

/// One single-line field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OAuth2FieldId {
    AuthUrl,
    TokenUrl,
    ClientId,
    ClientSecret,
    Scope,
    Username,
    Password,
}

impl OAuth2FieldId {
    const ALL: [OAuth2FieldId; 7] = [
        OAuth2FieldId::AuthUrl,
        OAuth2FieldId::TokenUrl,
        OAuth2FieldId::ClientId,
        OAuth2FieldId::ClientSecret,
        OAuth2FieldId::Scope,
        OAuth2FieldId::Username,
        OAuth2FieldId::Password,
    ];

    pub(crate) fn is_secret(self) -> bool {
        matches!(self, OAuth2FieldId::ClientSecret | OAuth2FieldId::Password)
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            OAuth2FieldId::AuthUrl => "auth-url",
            OAuth2FieldId::TokenUrl => "token-url",
            OAuth2FieldId::ClientId => "client-id",
            OAuth2FieldId::ClientSecret => "client-secret",
            OAuth2FieldId::Scope => "scope",
            OAuth2FieldId::Username => "oauth2-username",
            OAuth2FieldId::Password => "oauth2-password",
        }
    }

    fn label(self) -> &'static str {
        match self {
            OAuth2FieldId::AuthUrl => "Auth URL",
            OAuth2FieldId::TokenUrl => "Token URL",
            OAuth2FieldId::ClientId => "Client ID",
            OAuth2FieldId::ClientSecret => "Client secret",
            OAuth2FieldId::Scope => "Scope",
            OAuth2FieldId::Username => "Username",
            OAuth2FieldId::Password => "Password",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            OAuth2FieldId::AuthUrl => "https://idp.example.com/authorize",
            OAuth2FieldId::TokenUrl => "https://idp.example.com/token",
            OAuth2FieldId::ClientId => "Client ID",
            OAuth2FieldId::ClientSecret => "Client secret, e.g. {{client_secret}}",
            OAuth2FieldId::Scope => "Space-separated, e.g. read write",
            OAuth2FieldId::Username => "Username",
            OAuth2FieldId::Password => "Password, e.g. {{password}}",
        }
    }
}

/// A stored field: masked for a credential, with its unmasked twin while revealed.
struct Field {
    input: Entity<TextInput>,
    revealed_input: Option<Entity<TextInput>>,
    revealed: bool,
    reveal_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Field {
    fn shown(&self) -> &Entity<TextInput> {
        match &self.revealed_input {
            Some(revealed_input) if self.revealed => revealed_input,
            _ => &self.input,
        }
    }
}

/// A token being obtained: the stored flow (dropping it cancels) and what it waits for.
struct PendingObtain {
    browser: bool,
    _task: Task<()>,
}

/// The OAuth 2.0 form's state.
pub(crate) struct OAuth2Form {
    /// The auth as imported or edited; its grant is rebuilt from the fields below.
    base: OAuth2Auth,
    grant: GrantKind,
    auth_url: String,
    use_pkce: bool,
    username: String,
    password: String,
    /// The request the token is stored for.
    request_id: ItemId,
    /// The installation key of the workspace the editor is bound to
    /// ([`bind_installation_key`]): the token is obtained, shown and
    /// cleared under it, the key this tab's sends read it under. `None` while
    /// unbound: no token can be stored.
    workspace_key: Option<String>,
    fields: [Field; OAuth2FieldId::ALL.len()],
    grant_focus: FocusHandle,
    pkce_focus: FocusHandle,
    get_token_focus: FocusHandle,
    cancel_focus: FocusHandle,
    clear_focus: FocusHandle,
    confirm_clear_focus: FocusHandle,
    keep_focus: FocusHandle,
    grant_menu: Option<(Entity<ContextMenu>, Subscription)>,
    pending: Option<PendingObtain>,
    clearing: Option<Task<()>>,
    confirm_clear: bool,
    error: Option<SharedString>,
    scopes: Arc<ScopeStack>,
    /// Where the client secret, password and code go, and where the browser signs in:
    /// the token and authorize URLs' hosts resolved against the scopes the obtain path
    /// uses — an imported `{{idp}}/token` must not hide its destination.
    token_host: TargetHost,
    authorize_host: TargetHost,
}

impl OAuth2Form {
    pub(crate) fn new(request_id: ItemId, window: &mut Window, cx: &mut Context<AuthTab>) -> Self {
        let fields = OAuth2FieldId::ALL.map(|id| {
            let (input, subscription) = make_field(id, id.is_secret(), window, cx);
            let mut subscriptions = vec![subscription];
            let revealed_input = id.is_secret().then(|| {
                let (twin, subscription) = make_field(id, false, window, cx);
                subscriptions.push(subscription);
                twin
            });
            Field {
                input,
                revealed_input,
                revealed: false,
                reveal_focus: cx.focus_handle().tab_stop(true),
                _subscriptions: subscriptions,
            }
        });
        let base = OAuth2Auth::default();
        let mut form = Self {
            grant: GrantKind::of(&base.grant),
            use_pkce: true,
            base,
            auth_url: String::new(),
            username: String::new(),
            password: String::new(),
            request_id,
            workspace_key: None,
            fields,
            grant_focus: cx.focus_handle().tab_stop(true),
            pkce_focus: cx.focus_handle().tab_stop(true),
            get_token_focus: cx.focus_handle().tab_stop(true),
            cancel_focus: cx.focus_handle().tab_stop(true),
            clear_focus: cx.focus_handle().tab_stop(true),
            confirm_clear_focus: cx.focus_handle().tab_stop(true),
            keep_focus: cx.focus_handle().tab_stop(true),
            grant_menu: None,
            pending: None,
            clearing: None,
            confirm_clear: false,
            error: None,
            scopes: Arc::new(ScopeStack::new()),
            token_host: TargetHost::Unknown,
            authorize_host: TargetHost::Unknown,
        };
        form.fill_all(cx);
        form.refresh_hosts();
        form
    }

    /// The auth as the form holds it.
    pub(crate) fn auth(&self) -> OAuth2Auth {
        let mut auth = self.base.clone();
        auth.grant = self.grant_value();
        auth
    }

    fn grant_value(&self) -> OAuth2Grant {
        match self.grant {
            GrantKind::AuthorizationCode => OAuth2Grant::AuthorizationCode {
                auth_url: self.auth_url.clone(),
                use_pkce: self.use_pkce,
            },
            GrantKind::ClientCredentials => OAuth2Grant::ClientCredentials,
            GrantKind::Password => OAuth2Grant::Password {
                username: self.username.clone(),
                password: self.password.clone(),
            },
            GrantKind::Implicit => OAuth2Grant::Implicit {
                auth_url: self.auth_url.clone(),
            },
        }
    }

    /// The grant the form uses now.
    #[cfg(test)]
    pub(crate) fn grant(&self) -> GrantKind {
        self.grant
    }

    /// Seed the form from an opened request's OAuth 2.0 auth.
    pub(crate) fn seed(&mut self, auth: &OAuth2Auth, cx: &mut Context<AuthTab>) {
        self.base = auth.clone();
        self.grant = GrantKind::of(&auth.grant);
        match &auth.grant {
            OAuth2Grant::AuthorizationCode { auth_url, use_pkce } => {
                self.auth_url = auth_url.clone();
                self.use_pkce = *use_pkce;
            }
            OAuth2Grant::Implicit { auth_url } => self.auth_url = auth_url.clone(),
            OAuth2Grant::Password { username, password } => {
                self.username = username.clone();
                self.password = password.clone();
            }
            OAuth2Grant::ClientCredentials => {}
        }
        self.fill_all(cx);
        self.refresh_hosts();
    }

    /// Re-resolve the token and authorize URLs' hosts.
    fn refresh_hosts(&mut self) {
        self.token_host = target_host(&self.base.token_url, &self.scopes);
        self.authorize_host = target_host(&self.auth_url, &self.scopes);
    }

    /// The token URL's resolved host, when it names one.
    #[cfg(test)]
    pub(crate) fn token_host(&self) -> Option<String> {
        match &self.token_host {
            TargetHost::Host(host) => Some(host.clone()),
            TargetHost::Secret | TargetHost::Unknown => None,
        }
    }

    /// The text the token host line shows.
    #[cfg(test)]
    pub(crate) fn token_host_line(&self) -> SharedString {
        crate::auth_forms::sent_to_line(&self.token_host).0
    }

    /// The credential values the REQ-VAR-SHARE-03 nudge checks for literal text.
    pub(crate) fn secret_values(&self) -> [Option<&str>; 2] {
        [Some(&self.base.client_secret), Some(&self.password)]
    }

    /// The input behind `id` as it is on screen.
    pub(crate) fn input(&self, id: OAuth2FieldId) -> &Entity<TextInput> {
        self.field(id).shown()
    }

    /// The inline error, as it reads.
    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    /// Whether a token is being obtained.
    #[cfg(test)]
    pub(crate) fn is_obtaining(&self) -> bool {
        self.pending.is_some()
    }

    /// Store the scopes and re-highlight every field.
    pub(crate) fn set_scopes(&mut self, scopes: Arc<ScopeStack>, cx: &mut Context<AuthTab>) {
        self.scopes = scopes;
        self.refresh_hosts();
        self.refresh_highlights(cx);
    }

    fn refresh_highlights(&self, cx: &mut Context<AuthTab>) {
        for field in &self.fields {
            for input in std::iter::once(&field.input).chain(&field.revealed_input) {
                variable_highlight::apply_to_input(input, &self.scopes, cx);
            }
        }
    }

    /// Mask every credential again — on a type switch and a (re)seed.
    pub(crate) fn mask_all(&mut self, cx: &mut Context<AuthTab>) {
        for id in OAuth2FieldId::ALL {
            if self.field(id).revealed {
                self.set_revealed(id, false, cx);
            }
        }
    }

    fn fill_all(&mut self, cx: &mut Context<AuthTab>) {
        self.mask_all(cx);
        for id in OAuth2FieldId::ALL {
            self.fill_field(id, cx);
        }
    }

    /// A credential's unmasked twin, whether on screen or not.
    #[cfg(test)]
    pub(crate) fn revealed_twin(&self, id: OAuth2FieldId) -> Option<Entity<TextInput>> {
        self.field(id).revealed_input.clone()
    }

    /// Show or mask a credential field.
    pub(crate) fn set_revealed(
        &mut self,
        id: OAuth2FieldId,
        revealed: bool,
        cx: &mut Context<AuthTab>,
    ) {
        if !id.is_secret() {
            return;
        }
        self.fields[id as usize].revealed = revealed;
        self.fill_field(id, cx);
        if !revealed {
            // The unmasked twin keeps no copy of the value while it is off screen.
            if let Some(twin) = self.fields[id as usize].revealed_input.clone() {
                twin.update(cx, |twin, cx| twin.set_text("", cx));
            }
        }
    }

    fn fill_field(&self, id: OAuth2FieldId, cx: &mut Context<AuthTab>) {
        let text = self.field_value(id).to_owned();
        let input = self.input(id).clone();
        input.update(cx, |input, cx| input.set_text(&text, cx));
        variable_highlight::apply_to_input(&input, &self.scopes, cx);
    }

    fn field(&self, id: OAuth2FieldId) -> &Field {
        // Built from `OAuth2FieldId::ALL` in declaration order: an id's discriminant is
        // its slot in the fixed-size array.
        &self.fields[id as usize]
    }

    fn field_value(&self, id: OAuth2FieldId) -> &str {
        match id {
            OAuth2FieldId::AuthUrl => &self.auth_url,
            OAuth2FieldId::TokenUrl => &self.base.token_url,
            OAuth2FieldId::ClientId => &self.base.client_id,
            OAuth2FieldId::ClientSecret => &self.base.client_secret,
            OAuth2FieldId::Scope => &self.base.scope,
            OAuth2FieldId::Username => &self.username,
            OAuth2FieldId::Password => &self.password,
        }
    }

    /// Store an edited field; whether anything changed.
    fn set_field_value(&mut self, id: OAuth2FieldId, text: String) -> bool {
        if self.field_value(id) == text {
            return false;
        }
        let slot = match id {
            OAuth2FieldId::AuthUrl => &mut self.auth_url,
            OAuth2FieldId::TokenUrl => &mut self.base.token_url,
            OAuth2FieldId::ClientId => &mut self.base.client_id,
            OAuth2FieldId::ClientSecret => &mut self.base.client_secret,
            OAuth2FieldId::Scope => &mut self.base.scope,
            OAuth2FieldId::Username => &mut self.username,
            OAuth2FieldId::Password => &mut self.password,
        };
        *slot = text;
        true
    }

    /// What the status line says: the token's type and expiry, never the token.
    pub(crate) fn status_text(&self, cx: &App) -> SharedString {
        match self.token_status(cx) {
            None => SharedString::new_static("No token"),
            Some(status) => {
                let token_type = status.token_type;
                match status.expires_at {
                    None => format!("{token_type} token stored, no expiry given").into(),
                    Some(expires_at) if expires_at <= OffsetDateTime::now_utc() => {
                        format!("{token_type} token expired {}", utc_minute(expires_at)).into()
                    }
                    Some(expires_at) => {
                        format!("{token_type} token valid until {}", utc_minute(expires_at)).into()
                    }
                }
            }
        }
    }

    /// Whether a token can be stored for this request and grant at all: a client with a
    /// workspace key.
    fn has_token_key(&self, cx: &App) -> bool {
        cx.try_global::<RequestClient>().is_some_and(|client| {
            client
                .0
                .read(cx)
                .oauth2_token_key_in(
                    self.workspace_key.as_deref(),
                    &self.request_id,
                    &self.grant_value(),
                )
                .is_some()
        })
    }

    /// The stored token's status for this request and grant, from the client's
    /// registry. `None` without a client, a workspace key, or a token.
    fn token_status(&self, cx: &App) -> Option<TokenStatus> {
        let client = cx.try_global::<RequestClient>()?.0.read(cx);
        let key = client.oauth2_token_key_in(
            self.workspace_key.as_deref(),
            &self.request_id,
            &self.grant_value(),
        )?;
        client.oauth2_tokens().status(&key)
    }
}

/// `at` to the minute, in UTC: the zone is named so the line never misleads.
fn utc_minute(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute()
    )
}

/// Build one stored field, masked or not, and wire its edits to the tab.
fn make_field(
    id: OAuth2FieldId,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<AuthTab>,
) -> (Entity<TextInput>, Subscription) {
    let input = make_input(id.label(), id.placeholder(), masked, window, cx);
    let subscription = cx.subscribe_in(&input, window, move |tab, input, event, _window, cx| {
        tab.on_oauth2_field_changed(id, input, event, cx);
    });
    (input, subscription)
}

impl AuthTab {
    /// Obtain, show and clear this request's OAuth 2.0 token under `workspace_key`: the
    /// installation key of the workspace the editor is bound to, or `None` while unbound.
    fn set_oauth2_workspace_key(&mut self, workspace_key: Option<String>, cx: &mut Context<Self>) {
        if self.oauth2.workspace_key != workspace_key {
            self.oauth2.workspace_key = workspace_key;
            // A confirmation asked about the previous workspace's token.
            self.oauth2.confirm_clear = false;
            cx.notify();
        }
    }

    /// Choose the OAuth 2.0 grant — the grant picker's entries run here.
    pub fn set_oauth2_grant(&mut self, grant: GrantKind, cx: &mut Context<Self>) {
        if self.oauth2.grant == grant {
            return;
        }
        self.oauth2.grant = grant;
        self.oauth2.error = None;
        self.oauth2.confirm_clear = false;
        self.forms_edited(cx);
    }

    /// Turn PKCE on or off for the authorization-code grant.
    pub fn set_oauth2_pkce(&mut self, use_pkce: bool, cx: &mut Context<Self>) {
        if self.oauth2.use_pkce != use_pkce {
            self.oauth2.use_pkce = use_pkce;
            self.forms_edited(cx);
        }
    }

    /// "Get new access token": the editor runs it with its send inputs.
    pub fn request_oauth2_token(&mut self, cx: &mut Context<Self>) {
        if self.oauth2.pending.is_some() {
            return;
        }
        cx.emit(AuthTabEvent::OAuth2Token(OAuth2TokenRequest::Obtain));
    }

    /// Cancel the flow in progress: dropping its task closes a browser grant's
    /// listener and drops the token request.
    pub fn cancel_oauth2_token(&mut self, cx: &mut Context<Self>) {
        if self.oauth2.pending.take().is_some() {
            cx.notify();
        }
    }

    /// "Clear token": the first press asks, the confirmation deletes.
    pub fn ask_clear_oauth2_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.oauth2.confirm_clear = true;
        window.focus(&self.oauth2.keep_focus, cx);
        cx.notify();
    }

    /// The confirmation's "Delete token": the editor deletes it with its keychain.
    pub fn confirm_clear_oauth2_token(&mut self, cx: &mut Context<Self>) {
        self.oauth2.confirm_clear = false;
        cx.emit(AuthTabEvent::OAuth2Token(OAuth2TokenRequest::Clear));
        cx.notify();
    }

    /// The confirmation's "Keep".
    pub fn keep_oauth2_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.oauth2.confirm_clear = false;
        window.focus(&self.oauth2.clear_focus, cx);
        cx.notify();
    }

    /// Run the grant with `input` — the editor's send inputs — and keep the flow as
    /// this form's stored task.
    fn obtain_oauth2_token(&mut self, input: SendInput, cx: &mut Context<Self>) {
        let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        else {
            self.oauth2.error = Some(SharedString::new_static(CLIENT_UNAVAILABLE));
            cx.notify();
            return;
        };
        let (url_sender, url_receiver) = oneshot::channel();
        let open_url = move |url| {
            if url_sender.send(url).is_err() {
                // The form stopped waiting (Cancel): the browser is not opened.
            }
        };
        let workspace_key = self.oauth2.workspace_key.clone();
        let obtain = client.update(cx, |client, cx| {
            client.obtain_oauth2_token_in(input, workspace_key.as_deref(), open_url, cx)
        });
        let task = cx.spawn(async move |tab, cx| {
            let browser = cx.clone();
            let open_browser = async move {
                if let Ok(url) = url_receiver.await {
                    browser.update(|cx| cx.open_url(url.as_str()));
                }
            };
            let ((), result) = futures::join!(open_browser, obtain);
            if tab
                .update(cx, |tab, cx| tab.finish_oauth2_token(result, cx))
                .is_err()
            {
                // The tab closed while the token was obtained; the token is stored
                // and the next send finds it.
            }
        });
        self.oauth2.error = None;
        self.oauth2.pending = Some(PendingObtain {
            browser: self.oauth2.grant.is_browser(),
            _task: task,
        });
        cx.notify();
    }

    fn finish_oauth2_token(
        &mut self,
        result: Result<TokenStatus, ObtainError>,
        cx: &mut Context<Self>,
    ) {
        self.oauth2.pending = None;
        self.oauth2.error = result
            .err()
            .map(|error| SharedString::from(error.user_message()));
        cx.notify();
    }

    /// Delete this request's token for the current grant from `secrets` on a
    /// background task, then show the new status (or why it failed).
    fn clear_oauth2_token(&mut self, secrets: Arc<dyn SecretStore>, cx: &mut Context<Self>) {
        let Some(client) = cx
            .try_global::<RequestClient>()
            .map(|client| client.0.clone())
        else {
            self.oauth2.error = Some(SharedString::new_static(CLIENT_UNAVAILABLE));
            cx.notify();
            return;
        };
        let client = client.read(cx);
        let Some(key) = client.oauth2_token_key_in(
            self.oauth2.workspace_key.as_deref(),
            &self.oauth2.request_id,
            &self.oauth2.grant_value(),
        ) else {
            // No workspace key: nothing can have been stored for this request.
            return;
        };
        let tokens = client.oauth2_tokens();
        let deleted = cx.background_spawn(async move { tokens.clear(secrets.as_ref(), &key) });
        self.oauth2.clearing = Some(cx.spawn(async move |tab, cx| {
            let result = deleted.await;
            if tab
                .update(cx, |tab, cx| {
                    tab.oauth2.clearing = None;
                    tab.oauth2.error = match result {
                        Ok(()) | Err(SecretError::NotFound { .. }) => None,
                        Err(_) => Some(SharedString::new_static(
                            "The OS keychain could not delete the OAuth 2.0 token. Unlock \
                             the keychain, then try again.",
                        )),
                    };
                    cx.notify();
                })
                .is_err()
            {
                // The tab closed; the keychain call already ran.
            }
        }));
    }

    /// A field was edited (or echoed a programmatic fill, compared into a no-op).
    fn on_oauth2_field_changed(
        &mut self,
        id: OAuth2FieldId,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        // Only the input on screen edits: a hidden twin's refill must not write back.
        if self.oauth2.input(id) != input {
            return;
        }
        let input = input.clone();
        variable_highlight::apply_to_input(&input, &self.oauth2.scopes, cx);
        let text = input.read(cx).text();
        if self.oauth2.set_field_value(id, text) {
            if matches!(id, OAuth2FieldId::TokenUrl | OAuth2FieldId::AuthUrl) {
                self.oauth2.refresh_hosts();
            }
            self.forms_edited(cx);
        }
    }

    fn open_grant_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.oauth2.grant_menu.is_some() {
            return;
        }
        let tab = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            for grant in GrantKind::ALL {
                let tab = tab.clone();
                menu = menu.entry(grant.label(), move |_event, _window, cx| {
                    if tab
                        .update(cx, |tab, cx| tab.set_oauth2_grant(grant, cx))
                        .is_err()
                    {
                        // The tab was dropped while the menu was open; nothing to edit.
                    }
                });
            }
            menu
        });
        let subscription = cx.subscribe_in(
            &menu,
            window,
            |tab: &mut AuthTab, _menu, event: &ContextMenuEvent, window, cx| {
                if *event != ContextMenuEvent::Dismissed {
                    return;
                }
                tab.oauth2.grant_menu = None;
                window.focus(&tab.oauth2.grant_focus, cx);
                cx.notify();
            },
        );
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.oauth2.grant_menu = Some((menu, subscription));
        cx.notify();
    }

    /// The OAuth 2.0 form's rows.
    pub(crate) fn oauth2_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let form = &self.oauth2;
        let mut rows = vec![form_row(
            Some(("grant", "Grant type")),
            self.render_grant_control(cx),
            (form.grant == GrantKind::Implicit).then(|| {
                note(
                    "auth-oauth2-legacy",
                    IconName::TriangleAlert,
                    Color::Warning,
                    SharedString::new_static(
                        "Implicit is a legacy grant: the token comes back in the browser URL. \
                         Use Authorization code with PKCE where the provider allows it.",
                    ),
                    cx,
                )
            }),
            cx,
        )];
        rows.extend(
            form.grant
                .fields()
                .iter()
                .map(|id| self.render_oauth2_field(*id, cx)),
        );
        if form.grant == GrantKind::AuthorizationCode {
            let tab = cx.weak_entity();
            let state = if form.use_pkce {
                ToggleState::Selected
            } else {
                ToggleState::Unselected
            };
            let pkce = Toggle::new(
                ElementId::Name(SharedString::new_static("auth-oauth2-pkce")),
                "Use PKCE (recommended)",
                state,
            )
            .focus_handle(form.pkce_focus.clone())
            .on_change(move |state, _window, cx| {
                if tab
                    .update(cx, |tab, cx| tab.set_oauth2_pkce(state.is_selected(), cx))
                    .is_err()
                {
                    // The tab was dropped between click and callback; nothing to edit.
                }
            })
            .into_any_element();
            rows.push(form_row(Some(("pkce", "PKCE")), pkce, None, cx));
        }
        if form.grant.is_browser() {
            rows.push(form_row(
                Some(("sign-in-at", "Sign-in at")),
                render_sent_to("auth-oauth2-authorize-host", &form.authorize_host),
                None,
                cx,
            ));
        }
        if form.grant != GrantKind::Implicit {
            rows.push(form_row(
                Some(("sent-to", "Sent to")),
                render_sent_to("auth-oauth2-token-host", &form.token_host),
                None,
                cx,
            ));
        }
        rows.push(form_row(
            Some(("token", "Token")),
            self.render_token_actions(cx),
            Some(self.render_token_status(cx)),
            cx,
        ));
        rows
    }

    fn render_grant_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.oauth2;
        let menu = form.grant_menu.as_ref().map(|(menu, _)| menu.clone());
        let open = menu.is_some();
        h_flex()
            .relative()
            .child(
                Button::new(
                    ElementId::from(&form.grant_focus),
                    SharedString::new_static(form.grant.label()),
                )
                .size(ButtonSize::Medium)
                .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
                // Hidden while its own menu is open.
                .tooltip(Tooltip::text("How the token is obtained").hidden(open))
                .focus_handle(form.grant_focus.clone())
                .on_click(cx.listener(|tab, _event, window, cx| tab.open_grant_menu(window, cx))),
            )
            .children(floating_menu(&menu, px_to_rems(CONTROL_HEIGHT_PX), cx))
            .into_any_element()
    }

    fn render_oauth2_field(&self, id: OAuth2FieldId, cx: &mut Context<Self>) -> AnyElement {
        let field = self.oauth2.field(id);
        let reveal = id.is_secret().then(|| {
            let (icon, verb) = if field.revealed {
                (IconName::EyeOff, "Hide")
            } else {
                (IconName::Eye, "Show")
            };
            let revealed = field.revealed;
            let key = id.key();
            div()
                .debug_selector(move || format!("auth-reveal-{key}"))
                .child(
                    IconButton::new(
                        ElementId::Name(SharedString::from(format!("auth-reveal-{key}"))),
                        icon,
                        Tooltip::text(format!("{verb} {}", id.label().to_lowercase())),
                    )
                    .size(ButtonSize::Default)
                    .focus_handle(field.reveal_focus.clone())
                    .on_click(cx.listener(move |tab, _event, _window, cx| {
                        tab.oauth2.set_revealed(id, !revealed, cx);
                        cx.notify();
                    })),
                )
                .into_any_element()
        });
        // A credential also wears "Use variable", beside its reveal toggle.
        let trailing = id.is_secret().then(|| {
            h_flex()
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(
                    self.variable_picker
                        .render(crate::variable_picker::CredentialSlot::OAuth2(id), cx),
                )
                .children(reveal)
                .into_any_element()
        });
        form_row(
            Some((id.key(), id.label())),
            framed_input(field.shown(), trailing, cx),
            None,
            cx,
        )
    }

    /// "Get new access token" (or Cancel while it runs) and "Clear token" (or its
    /// confirmation).
    fn render_token_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.oauth2;
        // The progress or confirmation sentence takes its own full-width line above the
        // buttons: inside the wrapping button row a narrow pane would squeeze it into a
        // thin column between them.
        let message = match (&form.pending, form.confirm_clear) {
            (Some(pending), _) => Some(
                h_flex()
                    .id(ElementId::Name(SharedString::new_static(
                        OAUTH2_PROGRESS_SELECTOR,
                    )))
                    .debug_selector(|| OAUTH2_PROGRESS_SELECTOR.to_string())
                    .role(Role::Status)
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .child(
                        Icon::new(IconName::LoaderCircle)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(wrapping(
                        Label::new(if pending.browser {
                            "Waiting for the sign-in in your browser…"
                        } else {
                            "Requesting a token…"
                        })
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                    ))
                    .into_any_element(),
            ),
            (None, true) => Some(
                h_flex()
                    .debug_selector(|| OAUTH2_CONFIRM_CLEAR_SELECTOR.to_string())
                    .w_full()
                    .min_w_0()
                    .child(wrapping(
                        Label::new(format!(
                            "Delete this request's {} token from the keychain? Tokens of \
                             other grants stay.",
                            form.grant.label().to_lowercase()
                        ))
                        .size(LabelSize::Small)
                        .color(Color::Warning),
                    ))
                    .into_any_element(),
            ),
            (None, false) => None,
        };
        let mut row = h_flex()
            .items_center()
            .flex_wrap()
            .gap(DynamicSpacing::Base04.rems(cx));
        row = match &form.pending {
            None => row.child(
                Button::new(
                    ElementId::Name(SharedString::new_static("auth-oauth2-get-token")),
                    "Get new access token",
                )
                .size(ButtonSize::Medium)
                .style(ButtonStyle::Outlined)
                .start_icon(Icon::new(IconName::Key).size(IconSize::Small))
                .tooltip(Tooltip::text(if form.grant.is_browser() {
                    "Sign in through your browser and store the token in the OS keychain"
                } else {
                    "Request a token from the token URL and store it in the OS keychain"
                }))
                .focus_handle(form.get_token_focus.clone())
                .on_click(cx.listener(|tab, _event, _window, cx| tab.request_oauth2_token(cx))),
            ),
            Some(_) => row.child(
                Button::new(
                    ElementId::Name(SharedString::new_static("auth-oauth2-cancel")),
                    "Cancel",
                )
                .size(ButtonSize::Medium)
                .tooltip(Tooltip::text("Stop waiting for the token"))
                .focus_handle(form.cancel_focus.clone())
                .on_click(cx.listener(|tab, _event, _window, cx| tab.cancel_oauth2_token(cx))),
            ),
        };
        row = if form.confirm_clear {
            row.child(
                Button::new(
                    ElementId::Name(SharedString::new_static("auth-oauth2-confirm-clear")),
                    "Delete token",
                )
                .size(ButtonSize::Medium)
                .style(ButtonStyle::Tinted(TintColor::Error))
                .tooltip(Tooltip::text(
                    "Delete the token; get a new one to send again",
                ))
                .focus_handle(form.confirm_clear_focus.clone())
                .on_click(
                    cx.listener(|tab, _event, _window, cx| tab.confirm_clear_oauth2_token(cx)),
                ),
            )
            .child(
                Button::new(
                    ElementId::Name(SharedString::new_static("auth-oauth2-keep")),
                    "Keep",
                )
                .size(ButtonSize::Medium)
                .tooltip(Tooltip::text("Keep the stored token"))
                .focus_handle(form.keep_focus.clone())
                .on_click(cx.listener(|tab, _event, window, cx| tab.keep_oauth2_token(window, cx))),
            )
        } else {
            row.child(
                Button::new(
                    ElementId::Name(SharedString::new_static("auth-oauth2-clear")),
                    "Clear token",
                )
                .size(ButtonSize::Medium)
                // Enabled with no status too: a token kept from an earlier run is in the
                // keychain before any send has loaded it.
                .disabled(!form.has_token_key(cx) || form.clearing.is_some())
                .tooltip(Tooltip::text(
                    "Delete the stored token from the OS keychain",
                ))
                .focus_handle(form.clear_focus.clone())
                .on_click(
                    cx.listener(|tab, _event, window, cx| tab.ask_clear_oauth2_token(window, cx)),
                ),
            )
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(DynamicSpacing::Base02.rems(cx))
            .children(message)
            .child(row)
            .into_any_element()
    }

    /// The status line and, under it, the last failure.
    fn render_token_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.oauth2;
        let status = form.status_text(cx);
        let stored = form.token_status(cx).is_some();
        v_flex()
            .min_w_0()
            .gap(DynamicSpacing::Base02.rems(cx))
            .child(
                h_flex()
                    .id(ElementId::Name(SharedString::new_static(
                        OAUTH2_STATUS_SELECTOR,
                    )))
                    .debug_selector(|| OAUTH2_STATUS_SELECTOR.to_string())
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .min_w_0()
                    .items_center()
                    .gap(DynamicSpacing::Base02.rems(cx))
                    .child(
                        Icon::new(if stored {
                            IconName::Lock
                        } else {
                            IconName::Circle
                        })
                        .size(IconSize::Small)
                        .color(Color::Muted),
                    )
                    .child(
                        Label::new(status.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    )
                    .tooltip(Tooltip::text(status).builder()),
            )
            .children(form.error.clone().map(|error| {
                note(
                    OAUTH2_ERROR_SELECTOR,
                    IconName::CircleAlert,
                    Color::Error,
                    error,
                    cx,
                )
            }))
            .into_any_element()
    }
}

/// An inline note with its icon, so its meaning never rests on colour alone.
fn note(
    selector: &'static str,
    icon: IconName,
    color: Color,
    text: SharedString,
    cx: &App,
) -> AnyElement {
    h_flex()
        .id(ElementId::Name(SharedString::new_static(selector)))
        .debug_selector(move || selector.to_string())
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .items_start()
        .gap(DynamicSpacing::Base02.rems(cx))
        .child(Icon::new(icon).size(IconSize::Small).color(color))
        .child(wrapping(
            Label::new(text).size(LabelSize::Small).color(color),
        ))
        .into_any_element()
}

/// An editor tab whose Auth tab runs the OAuth 2.0 token flow: the HTTP editor and the
/// GraphQL editor. One binding and one token handler serve both, so a tab's sends
/// and its Auth tab never name different workspaces, whichever kind the tab is.
pub(crate) trait OAuth2TokenHost: Sized + 'static {
    /// The tab's Auth tab, which obtains, shows and clears the token.
    fn token_auth_tab(&self) -> &Entity<AuthTab>;

    /// Store the installation key the tab's sends record and read their token under.
    /// Called only by [`bind_installation_key`].
    fn store_installation_key(&mut self, installation_key: Option<String>);

    /// What a send of this tab gets, HTTP-shaped: the token is obtained with it, so it
    /// lands where the tab's sends read it.
    fn token_send_input(&self, cx: &App) -> SendInput;

    /// The keychain the tab's sends resolve secrets from.
    fn token_secret_store(&self) -> Arc<dyn SecretStore>;
}

/// Bind `editor` to the workspace whose installation key is `installation_key` (`None`:
/// unbound): its sends record it and read their OAuth 2.0 token under it, and the Auth
/// tab obtains, shows and clears the token under it. The one setter the app binds
/// through, so a send and the Auth tab never name different workspaces.
pub(crate) fn bind_installation_key<E: OAuth2TokenHost>(
    editor: &mut E,
    installation_key: Option<String>,
    cx: &mut Context<E>,
) {
    editor.store_installation_key(installation_key.clone());
    editor.token_auth_tab().update(cx, |tab, cx| {
        tab.set_oauth2_workspace_key(installation_key, cx);
    });
}

/// The Auth tab asked for its OAuth 2.0 token to be obtained or cleared: both run with
/// `editor`'s send inputs, so the token lands where its sends read it.
pub(crate) fn run_oauth2_token_request<E: OAuth2TokenHost>(
    editor: &mut E,
    request: OAuth2TokenRequest,
    cx: &mut Context<E>,
) {
    match request {
        OAuth2TokenRequest::Obtain => {
            let input = editor.token_send_input(cx);
            editor
                .token_auth_tab()
                .update(cx, |tab, cx| tab.obtain_oauth2_token(input, cx));
        }
        OAuth2TokenRequest::Clear => {
            let secrets = editor.token_secret_store();
            editor
                .token_auth_tab()
                .update(cx, |tab, cx| tab.clear_oauth2_token(secrets, cx));
        }
    }
}

impl OAuth2TokenHost for RequestEditor {
    fn token_auth_tab(&self) -> &Entity<AuthTab> {
        &self.auth_tab
    }

    fn store_installation_key(&mut self, installation_key: Option<String>) {
        self.set_installation_key(installation_key);
    }

    fn token_send_input(&self, cx: &App) -> SendInput {
        SendInput {
            request: self.draft.clone(),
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

impl RequestEditor {
    /// Bind this tab to the workspace whose installation key is `installation_key`
    /// ([`bind_installation_key`]).
    pub fn bind_installation_key(
        &mut self,
        installation_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        bind_installation_key(self, installation_key, cx);
    }

    /// The Auth tab asked for its OAuth 2.0 token ([`run_oauth2_token_request`]).
    pub(crate) fn on_oauth2_token_request(
        &mut self,
        request: OAuth2TokenRequest,
        cx: &mut Context<Self>,
    ) {
        run_oauth2_token_request(self, request, cx);
    }
}

#[cfg(test)]
#[path = "oauth2_form_tests.rs"]
pub(crate) mod tests;
