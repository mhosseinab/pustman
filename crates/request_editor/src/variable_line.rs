//! The variable line under the active table (mockup section 1): every `{{variable}}`
//! the request uses, each with what it resolves to and where from ("Source:
//! Environment"), or — when nothing resolves it — what is missing and a "Set it…" that
//! opens the place to fix it.
//!
//! Security: a secret never shows its value here — a resolved secret is the mask
//! ([`MASK`]), whatever its local value is, and the line's strings are the only things
//! it renders (AGENTS.md › Security). The value of a secret is never read: the entry is
//! built from the binding's kind and whether a value or keychain key exists.
//!
//! `Decision:` "Set it…" runs existing paths only: a secret with no keychain value
//! dispatches `environment::EditSecret` (the door that puts the cursor in its
//! masked field); any other name opens the variables editor through its own
//! `env_editor::Open` action, built by name ([`OPEN_VARIABLES_EDITOR`]) because this
//! crate cannot depend on `environment_picker`. A build that fails (the editor is not
//! part of this app) is told to the user as a toast.
//!
//! For a name no scope defines, the open carries the name (`add`): the editor
//! opens on the active environment — the globals when none is active — with a row for it
//! already added and the cursor in its value field — the masked keychain field of a
//! Secret, the *local* value of a Default (never the shared one, which is committed with
//! the workspace). The row starts as a Secret ([`new_variable_is_secret`]) when the
//! request uses the name in an auth credential field ([`credential_variable_names`], over
//! `api_model`'s credential helpers), in a credential header's value
//! ([`api_model::is_credential_header`]), in a credential-named query parameter, or in
//! the URL's password, or when the name itself reads as a credential's
//! ([`api_model::looks_like_credential_name`]); otherwise Default. Once it is saved the
//! app's scope wire hands this editor the new scopes and the line resolves.
//!
//! The source names the active environment ("Source: Development") when the app's scope
//! wire gave the editor its name ([`RequestEditor::set_environment_name`]); other scopes
//! read by kind ("Global", "Collection").
//!
//! On a tab the scope wire left unbound while a workspace is open, a name nothing
//! resolves says the tab isn't connected to that workspace — the real reason — and
//! the button reads "Connect to <workspace> and set it…": it connects the tab, through
//! the connect confirm, before it opens the editor (`workspace_connect`).
//!
//! While another notice shows a name with its fix — the warning bar of a held-back send,
//! or the error panel of a send that failed on a secret — the line keeps that name's chip
//! marked "unresolved" and leaves the message and the fix to the notice
//! ([`VariableLineHost::noticed_names`]): one problem, one place (`unresolved_warning`).
//!
//! The line is recomputed when the draft or the scopes change
//! ([`RequestEditor::refresh_variable_line`]), never in `render`.

use api_model::{
    Auth, Body, HttpRequest, MASK, VariableKind, is_credential_header, looks_like_credential_name,
};
use gpui::{Action, AnyElement, App, Context, Window};
use pustman_actions::environment::EditSecret;
use ui::prelude::*;
use variables::{DynamicValues, ScopeKind, ScopeStack, spans};

use std::borrow::Cow;

use crate::RequestEditor;
use crate::unresolved_warning::keychain_resolves;
use crate::variable_hover::{SecretSources, scope_kind_of, scope_label};
use crate::workspace_connect::WorkspaceConnect;

/// Test hook: the variable line.
pub const VARIABLE_LINE_SELECTOR: &str = "variable-line";

/// The tallest the line grows (about three wrapped lines) before it scrolls.
const VARIABLE_LINE_MAX_HEIGHT_PX: f32 = 72.;

/// The variables editor's open action, owned by `environment_picker` (module docs).
pub const OPEN_VARIABLES_EDITOR: &str = "env_editor::Open";

/// What the line shows when the variables editor is not part of the app.
pub(crate) const NO_EDITOR_MESSAGE: &str =
    "The variables editor is not available — open a workspace to edit its variables.";

/// How an unresolved name is fixed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VariableFix {
    /// Set the secret's value in the keychain (`environment::EditSecret`).
    EditSecret(String),
    /// Open the variables editor on the active scope (`env_editor::Open`).
    OpenVariablesEditor,
}

/// What one name shows on the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryState {
    /// It resolves: `shown` is its value (the mask for a secret) and `source` the
    /// "Source: …" text. `secret` marks a masked secret — the flag, never the text,
    /// decides how it is drawn.
    Resolved {
        shown: String,
        source: String,
        secret: bool,
    },
    /// Nothing resolves it: `message` says what is missing; `fix` is "Set it…".
    Unresolved { message: String, fix: VariableFix },
}

/// One `{{name}}` of the request and what the line shows for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableLineEntry {
    pub name: String,
    pub state: EntryState,
}

impl VariableLineEntry {
    /// The chip's text: the placeholder itself.
    pub fn chip_text(&self) -> String {
        format!("{{{{{}}}}}", self.name)
    }

    /// The tooltip over a resolved value: its full text, for a plain value only — a
    /// secret is only ever the mask and carries none.
    pub fn value_tooltip(&self) -> Option<String> {
        match &self.state {
            EntryState::Resolved {
                shown,
                secret: false,
                ..
            } => Some(shown.clone()),
            EntryState::Resolved { secret: true, .. } | EntryState::Unresolved { .. } => None,
        }
    }

    /// Every string this entry paints — labels, button text and tooltips — exactly the
    /// ones `render_entry` draws (a test proves no secret value is among them).
    pub fn rendered_texts(&self) -> Vec<String> {
        let mut texts = vec![self.chip_text()];
        match &self.state {
            EntryState::Resolved { shown, source, .. } => {
                texts.extend([String::from("→"), shown.clone(), source.clone()]);
                texts.extend(self.value_tooltip());
            }
            EntryState::Unresolved { message, fix } => texts.extend([
                message.clone(),
                String::from(SET_IT_LABEL),
                String::from(fix_tooltip(fix)),
            ]),
        }
        texts
    }
}

/// The fix button's label.
const SET_IT_LABEL: &str = "Set it…";

/// What an unresolved entry says while another notice carries its message and fix.
const UNRESOLVED_LABEL: &str = "unresolved";

/// What the fix button's tooltip says it does.
pub(crate) fn fix_tooltip(fix: &VariableFix) -> &'static str {
    match fix {
        VariableFix::EditSecret(_) => "Set this secret's value in the keychain",
        VariableFix::OpenVariablesEditor => "Open the variables editor to define it",
    }
}

/// Every name the request's enabled parts use, in first-appearance order: the URL, the
/// query and path rows, the headers, the request's own auth fields and a raw body, then
/// `extra` — the fields a session tab sends that its HTTP shape has no place for.
fn request_variable_names(draft: &HttpRequest, extra: &[&str]) -> Vec<String> {
    let mut templates: Vec<&str> = vec![draft.url.as_str()];
    for row in draft
        .params
        .iter()
        .chain(&draft.path_variables)
        .chain(&draft.headers)
        .filter(|row| row.enabled)
    {
        templates.push(&row.key);
        templates.extend(row.value.as_deref());
    }
    match &draft.auth {
        Auth::Basic {
            username, password, ..
        } => templates.extend(username.as_deref().into_iter().chain(password.as_deref())),
        Auth::Bearer { token, .. } => templates.extend(token.as_deref()),
        Auth::ApiKey { key, value, .. } => {
            templates.extend(key.as_deref().into_iter().chain(value.as_deref()))
        }
        Auth::Digest(digest) => templates.extend([digest.username.as_str(), &digest.password]),
        Auth::OAuth2(oauth2) => {
            templates.extend([
                oauth2.token_url.as_str(),
                &oauth2.client_id,
                &oauth2.client_secret,
                &oauth2.scope,
            ]);
            if let api_model::OAuth2Grant::Password { username, password } = &oauth2.grant {
                templates.extend([username.as_str(), password]);
            }
        }
        Auth::AwsSigV4(aws) => {
            templates.extend([
                aws.access_key.as_str(),
                &aws.secret_key,
                &aws.region,
                &aws.service,
            ]);
            templates.extend(aws.session_token.as_deref());
        }
        Auth::JwtBearer(jwt) => templates.extend([jwt.secret_or_key.as_str(), &jwt.payload]),
        Auth::OAuth1(oauth1) => templates.extend([
            oauth1.consumer_key.as_str(),
            &oauth1.consumer_secret,
            &oauth1.token,
            &oauth1.token_secret,
        ]),
        Auth::Inherit | Auth::None | Auth::Unsupported(_) => {}
    }
    if let Body::Raw { text, .. } = &draft.body {
        templates.push(text);
    }
    templates.extend(extra);
    let empty = ScopeStack::new();
    let mut names: Vec<String> = Vec::new();
    for template in templates {
        for span in spans(template, &empty) {
            if !names.contains(&span.name) {
                names.push(span.name);
            }
        }
    }
    names
}

/// How a scope is named to the user: the active environment by its name when the wire
/// gave one ("Development"), every other scope by its kind ("Global", "Collection") —
/// the one naming the variable line and the "Use variable" picker share.
pub(crate) fn scope_display_name(
    kind: Option<ScopeKind>,
    environment_name: Option<&str>,
) -> String {
    match (kind, environment_name) {
        (Some(ScopeKind::Environment), Some(name)) => name.to_string(),
        _ => scope_label(kind),
    }
}

/// The text of every credential field of `auth`: Basic's password, Bearer's token, an
/// API key's value and the credentials [`Auth::extended_credentials`] names for the
/// other kinds.
pub(crate) fn credential_texts(auth: &Auth) -> Vec<String> {
    match auth {
        Auth::Basic { password, .. } => password.iter().cloned().collect(),
        Auth::Bearer { token, .. } => token.iter().cloned().collect(),
        Auth::ApiKey { value, .. } => value.iter().cloned().collect(),
        other => other.extended_credentials().unwrap_or_default(),
    }
}

/// Every `{{name}}` the auth uses in a credential field — Basic's password, Bearer's
/// token, an API key's value and the credentials [`Auth::extended_credentials`] names
/// for the other kinds (module docs).
pub(crate) fn credential_variable_names(auth: &Auth) -> Vec<String> {
    let texts = credential_texts(auth);
    let empty = ScopeStack::new();
    texts
        .iter()
        .flat_map(|text| spans(text, &empty))
        .map(|span| span.name)
        .collect()
}

/// Whether a variable added for `name` starts as a Secret (module docs): its name reads
/// as a credential's, or `request` uses it where a credential goes — an auth credential
/// field, a credential header's value, a credential-named query parameter's value, or
/// the URL's password.
pub(crate) fn new_variable_is_secret(name: &str, request: &HttpRequest) -> bool {
    let empty = ScopeStack::new();
    let uses = |text: &str| spans(text, &empty).iter().any(|span| span.name == name);
    let row_uses = |row: &api_model::KeyValue, credential_key: fn(&str) -> bool| {
        row.enabled && credential_key(&row.key) && row.value.as_deref().is_some_and(uses)
    };
    looks_like_credential_name(name)
        || credential_variable_names(&request.auth)
            .iter()
            .any(|used| used == name)
        || request
            .headers
            .iter()
            .any(|row| row_uses(row, is_credential_header))
        || request
            .params
            .iter()
            .any(|row| row_uses(row, looks_like_credential_name))
        || url_password(&request.url).is_some_and(uses)
}

/// The password part of a URL template's `user:password@` userinfo, read as text: a
/// template with `{{variables}}` in it is not a URL a parser accepts yet.
fn url_password(url: &str) -> Option<&str> {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let (userinfo, _host) = authority.rsplit_once('@')?;
    userinfo.split_once(':').map(|(_, password)| password)
}

/// `env_editor::Open`, built by name with the fields it reads (module docs): `add` names
/// the variable to add, `secret` its kind, `ticket` the field waiting for it. An error is
/// an app without the variables editor.
pub(crate) fn build_open_variables_editor(
    add: Option<&str>,
    secret: bool,
    ticket: Option<u64>,
    cx: &App,
) -> Option<Box<dyn Action>> {
    let params = serde_json::json!({ "add": add, "secret": secret, "ticket": ticket });
    cx.build_action(OPEN_VARIABLES_EDITOR, Some(params)).ok()
}

/// The line's state: its entries and the active environment's display name, which
/// names an environment source and an undefined name.
#[derive(Default)]
pub(crate) struct VariableLine {
    entries: Vec<VariableLineEntry>,
    environment_name: Option<String>,
}

/// What a tab hands the line to compute and fix it: the request as HTTP sends it (a
/// session or GraphQL tab passes its HTTP shape), its scopes, its keychain and the
/// workspace connection offer.
pub(crate) struct LineInputs<'a> {
    pub request: Cow<'a, HttpRequest>,
    /// Templates the tab sends outside its HTTP shape (a Socket.IO path, namespace and
    /// auth payload; a WebSocket's subprotocols).
    pub extra: Vec<&'a str>,
    pub scopes: &'a ScopeStack,
    pub sources: &'a SecretSources,
    pub connect: &'a WorkspaceConnect,
}

impl VariableLine {
    pub(crate) fn entries(&self) -> &[VariableLineEntry] {
        &self.entries
    }

    pub(crate) fn environment_name(&self) -> Option<&str> {
        self.environment_name.as_deref()
    }

    /// How `name` is fixed, while the line shows it unresolved.
    pub(crate) fn fix_for(&self, name: &str) -> Option<VariableFix> {
        self.entries
            .iter()
            .find(|entry| entry.name == name)
            .and_then(|entry| match &entry.state {
                EntryState::Unresolved { fix, .. } => Some(fix.clone()),
                EntryState::Resolved { .. } => None,
            })
    }

    /// Set the environment name; whether it changed.
    pub(crate) fn set_environment_name(&mut self, name: Option<String>) -> bool {
        let changed = self.environment_name != name;
        self.environment_name = name;
        changed
    }

    /// How the line names a scope: the active environment by its name when known.
    fn scope_name(&self, kind: Option<ScopeKind>) -> String {
        scope_display_name(kind, self.environment_name.as_deref())
    }

    fn compute(&self, inputs: &LineInputs) -> Vec<VariableLineEntry> {
        request_variable_names(&inputs.request, &inputs.extra)
            .into_iter()
            .map(|name| {
                let state = self.entry_state(&name, inputs);
                VariableLineEntry { name, state }
            })
            .collect()
    }

    /// What `name` shows. A secret's value is never read — only whether one exists.
    fn entry_state(&self, name: &str, inputs: &LineInputs) -> EntryState {
        if DynamicValues::is_dynamic_name(name) {
            return EntryState::Resolved {
                shown: String::from("generated at send"),
                source: String::from("Source: Dynamic"),
                secret: false,
            };
        }
        let scopes = inputs.scopes;
        let source = || format!("Source: {}", self.scope_name(scope_kind_of(scopes, name)));
        match scopes.find(name) {
            Some(binding) if binding.variable.kind == VariableKind::Secret => {
                if binding.value.is_some() || keychain_resolves(name, scopes, inputs.sources) {
                    EntryState::Resolved {
                        shown: MASK.to_string(),
                        source: source(),
                        secret: true,
                    }
                } else {
                    EntryState::Unresolved {
                        message: String::from("is a secret with no value in the keychain."),
                        fix: VariableFix::EditSecret(name.to_string()),
                    }
                }
            }
            Some(binding) => match binding.value {
                Some(value) => EntryState::Resolved {
                    shown: value.to_string(),
                    source: source(),
                    secret: false,
                },
                None => EntryState::Unresolved {
                    message: format!(
                        "has no value in {}.",
                        self.scope_name(scope_kind_of(scopes, name))
                    ),
                    fix: VariableFix::OpenVariablesEditor,
                },
            },
            None if let Some(message) = inputs.connect.unresolved_message() => {
                EntryState::Unresolved {
                    message,
                    fix: VariableFix::OpenVariablesEditor,
                }
            }
            None if let Some(kind) = scopes.disabled_in(name) => EntryState::Unresolved {
                message: format!("is disabled in {}.", self.scope_name(Some(kind))),
                fix: VariableFix::OpenVariablesEditor,
            },
            None => {
                let has_environment = scopes
                    .scopes()
                    .iter()
                    .any(|scope| scope.kind == ScopeKind::Environment);
                EntryState::Unresolved {
                    message: match (has_environment, &self.environment_name) {
                        (true, Some(environment)) => format!("is not defined in {environment}."),
                        (true, None) => String::from("is not defined in the active environment."),
                        (false, _) => String::from("is not defined in any scope."),
                    },
                    fix: VariableFix::OpenVariablesEditor,
                }
            }
        }
    }
}

/// A tab that shows the variable line — the HTTP, GraphQL, WebSocket and Socket.IO
/// editors share this one implementation.
pub(crate) trait VariableLineHost: Sized + 'static {
    fn line(&self) -> &VariableLine;
    fn line_mut(&mut self) -> &mut VariableLine;
    fn line_inputs(&self) -> LineInputs<'_>;

    /// The unresolved names another notice already shows with their fix — the warning
    /// bar a held-back send raised, or the error panel of a send that failed on a
    /// secret. The line keeps their chips but leaves the message and the fix to that
    /// notice, so one problem is said in one place (module docs).
    fn noticed_names(&self, _cx: &App) -> Vec<String> {
        Vec::new()
    }

    /// Recompute the line from the draft and the scopes — on a change, never in `render`.
    fn refresh_line(&mut self, cx: &mut Context<Self>) {
        let entries = self.line().compute(&self.line_inputs());
        if entries != self.line().entries {
            self.line_mut().entries = entries;
            cx.notify();
        }
    }

    /// Run `fix` for `name` — the "Set it…" button's path. A name no scope defines is
    /// carried into the editor so its row is already added (module docs).
    fn apply_line_fix(
        &self,
        name: &str,
        fix: &VariableFix,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An unconnected tab connects first (`workspace_connect`): a variable
        // defined for it while it is unbound could never resolve in it. Once connected,
        // the fix is the one the connected tab's line names — none when it resolves.
        let editor = cx.weak_entity();
        let owned_name = name.to_string();
        let offered = self
            .line_inputs()
            .connect
            .connect_then(window, cx, move |window, cx| {
                if editor
                    .update(cx, |editor, cx| {
                        if let Some(fix) = editor.line().fix_for(&owned_name) {
                            editor.run_line_fix(&owned_name, &fix, window, cx);
                        }
                    })
                    .is_err()
                {
                    // Handled: the tab closed before the connection landed; there is no
                    // line left to fix.
                }
            });
        if !offered {
            self.run_line_fix(name, fix, window, cx);
        }
    }

    /// Run `fix` for `name` on the tab as it is bound now.
    fn run_line_fix(
        &self,
        name: &str,
        fix: &VariableFix,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match fix {
            VariableFix::EditSecret(name) => {
                window.dispatch_action(Box::new(EditSecret { name: name.clone() }), cx)
            }
            VariableFix::OpenVariablesEditor => {
                let inputs = self.line_inputs();
                let add = inputs.scopes.find(name).is_none().then_some(name);
                let secret = add.is_some_and(|name| new_variable_is_secret(name, &inputs.request));
                match build_open_variables_editor(add, secret, None, cx) {
                    Some(action) => window.dispatch_action(action, cx),
                    None => crate::save::show_toast(
                        window.window_handle(),
                        NO_EDITOR_MESSAGE,
                        Severity::Error,
                        cx,
                    ),
                }
            }
        }
    }

    /// The line under the active table; `None` when the request uses no variables.
    fn render_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.line().entries.is_empty() {
            return None;
        }
        let mut line = h_flex()
            .id(SharedString::new_static(VARIABLE_LINE_SELECTOR))
            .debug_selector(|| VARIABLE_LINE_SELECTOR.to_string())
            .flex_wrap()
            .min_w_0()
            .flex_none()
            // Capped and scrolling: many variables never push the tab out of view.
            .max_h(px_to_rems(VARIABLE_LINE_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .gap_x(DynamicSpacing::Base12.rems(cx))
            .gap_y(DynamicSpacing::Base02.rems(cx));
        let set_it = self.line_inputs().connect.set_it_label();
        let noticed = self.noticed_names(cx);
        for entry in &self.line().entries {
            let covered = noticed.contains(&entry.name);
            line = line.child(render_entry(entry, set_it.clone(), covered, cx));
        }
        Some(line.into_any_element())
    }
}

impl VariableLineHost for RequestEditor {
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
            request: Cow::Borrowed(&self.draft),
            extra: Vec::new(),
            scopes: &self.scopes,
            sources: &self.secret_sources,
            connect: &self.workspace_connect,
        }
    }
}

impl RequestEditor {
    /// The line as it shows now — what a test reads.
    pub fn variable_line(&self) -> &[VariableLineEntry] {
        self.variable_line.entries()
    }

    /// The active environment's display name, what the line names an environment
    /// source and an undefined name by (the app's scope wire sets it beside the scopes).
    pub fn set_environment_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.variable_line.set_environment_name(name.clone()) {
            // The Auth tab's "Use variable" menu names sources the same way.
            self.auth_tab
                .update(cx, |tab, cx| tab.set_environment_name(name, cx));
            self.refresh_line(cx);
        }
    }

    pub(super) fn refresh_variable_line(&mut self, cx: &mut Context<Self>) {
        self.refresh_line(cx);
    }

    pub(super) fn render_variable_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_line(cx)
    }
}

/// One entry of the line; `set_it` is the connect-and-set label of a tab that may be
/// connected (`workspace_connect`).
fn render_entry<T: VariableLineHost>(
    entry: &VariableLineEntry,
    set_it: Option<String>,
    covered: bool,
    cx: &mut Context<T>,
) -> AnyElement {
    let resolved = matches!(entry.state, EntryState::Resolved { .. });
    let severity = if resolved {
        Severity::Success
    } else {
        Severity::Error
    };
    let chip = div()
        .flex_none()
        .px(DynamicSpacing::Base04.rems(cx))
        .rounded_sm()
        .bg(severity.background(cx))
        .when(!resolved, |chip| {
            chip.border_1()
                .border_dashed()
                .border_color(severity.border(cx))
        })
        .child(content_text(
            SharedString::from(entry.chip_text()),
            if resolved {
                Color::Success
            } else {
                Color::Error
            },
            cx,
        ));
    let row = h_flex()
        .id(SharedString::from(format!("variable-line-{}", entry.name)))
        .debug_selector({
            let selector = format!("variable-line-{}", entry.name);
            move || selector
        })
        .min_w_0()
        .max_w_full()
        .gap(DynamicSpacing::Base06.rems(cx))
        .child(chip);
    match &entry.state {
        EntryState::Resolved { shown, source, .. } => {
            let tooltip = entry.value_tooltip();
            row.child(content_text(
                SharedString::new_static("→"),
                Color::Default,
                cx,
            ))
            .child(
                div()
                    .id(SharedString::from(format!("variable-value-{}", entry.name)))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(content_text(
                        SharedString::from(shown.clone()),
                        Color::Default,
                        cx,
                    ))
                    // A plain value truncates with its full text in the tooltip; a
                    // secret is only ever the mask, so it gets none.
                    .when_some(tooltip, |this, tooltip| {
                        this.tooltip(Tooltip::text(tooltip).builder())
                    }),
            )
            .child(
                Label::new(SharedString::from(source.clone()))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
        }
        // Another notice says what is missing and offers the fix: the chip stays, marked
        // unresolved in words too (never by color alone).
        EntryState::Unresolved { .. } if covered => row
            .child(
                Label::new(SharedString::new_static(UNRESOLVED_LABEL))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element(),
        EntryState::Unresolved { message, fix } => {
            let fix = fix.clone();
            let name = entry.name.clone();
            // On a tab that may be connected the button says it connects too
            // (`workspace_connect`).
            let (label, tooltip) = match set_it {
                Some(label) => (
                    SharedString::from(label),
                    "Connect this tab to the workspace, then define this variable",
                ),
                None => (SharedString::new_static(SET_IT_LABEL), fix_tooltip(&fix)),
            };
            row.child(
                Label::new(SharedString::from(message.clone()))
                    .size(LabelSize::Small)
                    .color(Color::Error),
            )
            .child(
                div()
                    .debug_selector({
                        let selector = format!("variable-fix-{}", entry.name);
                        move || selector
                    })
                    .child(
                        Button::new(
                            SharedString::from(format!("variable-fix-{}", entry.name)),
                            label,
                        )
                        // A real button, not a link: it is the fix, so it reads and
                        // takes focus like one.
                        .style(ButtonStyle::Outlined)
                        .size(ButtonSize::Default)
                        .tooltip(Tooltip::text(tooltip))
                        .on_click(cx.listener(
                            move |editor, _event, window, cx| {
                                editor.apply_line_fix(&name, &fix, window, cx)
                            },
                        )),
                    ),
            )
            .into_any_element()
        }
    }
}

/// Small text in the content font: the line quotes variable names and values as they
/// appear in the URL, so it draws them in the same font. `Label` always uses the UI font.
fn content_text(text: SharedString, color: Color, cx: &App) -> AnyElement {
    div()
        .font_buffer(cx)
        .text_ui_size(TextSize::Small, cx)
        .text_color(color.color(cx))
        .whitespace_nowrap()
        .child(text)
        .into_any_element()
}

#[cfg(test)]
#[path = "variable_line_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "variable_line_secret_guess_tests.rs"]
mod secret_guess_tests;

#[cfg(test)]
#[path = "variable_line_session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "variable_line_disabled_tests.rs"]
mod disabled_tests;
