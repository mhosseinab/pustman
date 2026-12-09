//! The Auth tab's forms for Digest, AWS Signature v4 and JWT Bearer (REQ-HTTP-06): one
//! form builder per kind on the label-column grid `auth_tab` lays every row on, each
//! field taking `{{variable}}` references exactly as Basic's do.
//!
//! The canonical state is the model's own structs ([`DigestAuth`], [`AwsSigV4Auth`],
//! [`JwtBearerAuth`]): the inputs mirror them, and an input's echo of a programmatic fill
//! is compared against them into a no-op (the `auth_tab` fields' rule). Every kind's
//! state is kept across type switches, `extra` included, so an import round-trips.
//!
//! `Decision:` a credential field (Digest password, SigV4 secret key and session token,
//! JWT secret or private key) starts masked and wears a reveal toggle. `text_input`'s
//! masked mode is fixed when a field is built, so each credential has an unmasked twin
//! that shows while revealed, filled from the canonical value as it comes on screen;
//! the value never changes. Switching the auth type or reseeding masks every field
//! again. No copy affordance is added here.
//!
//! `Decision:` the JWT payload and custom header are multi-line areas, checked on every
//! edit through `http_engine`'s own signer ([`jwt::sign`]) on a probe that carries no key:
//! the claims and the header are parsed before the key is read, so the JSON errors come
//! back with their line and column exactly as the send would report them, and the probe
//! stops at the missing key without signing anything. The signer reads the claims first,
//! so when it stops there a second probe with `{}` claims checks the header — an invalid
//! header is flagged even under an empty or broken payload. `{{variables}}` in the JSON
//! are blanked to a `0` of the same byte length first, so a reference inside a string or
//! in a value position never reads as a syntax error and the columns (serde_json counts
//! bytes) stay true. The error shows under its area and never blocks the edit; an empty
//! payload is not flagged while the user is still filling the form (the send reports it).
//!
//! `Decision:` the JWT form names the host the token is sent to, resolved from
//! the request URL against the tab's scopes. A URL that resolves through a secret
//! variable, or does not parse, shows a note instead of a guess.

use std::rc::Rc;
use std::sync::Arc;

use api_model::{
    ApiKeyLocation, AwsSigV4Auth, DigestAlgorithm, DigestAuth, HttpRequest, JwtAlgorithm,
    JwtBearerAuth, Method,
};
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Role, SharedString, Subscription, Window,
};
use http_engine::jwt::{self, JwtError};
use http_engine::{RequestBody, ResolvedRequest, SendSettings};
use serde_json::Value;
use text_input::{TextArea, TextInput, TextInputEvent};
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack, spans};

use crate::auth_tab::{
    AuthTab, AuthType, CONTROL_HEIGHT_PX, form_row, framed_input, location_label, make_input,
    wrapping,
};
use crate::variable_highlight;
use crate::variable_picker::{CredentialSlot, VariablePicker};

/// The JWT payload area's height: room for a few claims. A fixed height, not a least
/// one: the area sizes itself to its box, and an unsized box is 0 px and unclickable.
const PAYLOAD_HEIGHT_PX: f32 = 120.;

/// The custom header area's height: a `kid` or two.
const HEADER_HEIGHT_PX: f32 = 64.;

/// Postman's key for the custom JOSE header among a JWT auth's `extra` (what
/// `http_engine::jwt` reads).
const JWT_HEADER_FIELD: &str = "header";

/// The Digest algorithms, in the order the picker lists them.
const DIGEST_ALGORITHMS: [DigestAlgorithm; 4] = [
    DigestAlgorithm::Md5,
    DigestAlgorithm::Md5Sess,
    DigestAlgorithm::Sha256,
    DigestAlgorithm::Sha256Sess,
];

/// The JWS algorithms, in the order the picker lists them.
const JWT_ALGORITHMS: [JwtAlgorithm; 8] = [
    JwtAlgorithm::Hs256,
    JwtAlgorithm::Hs384,
    JwtAlgorithm::Hs512,
    JwtAlgorithm::Rs256,
    JwtAlgorithm::Rs384,
    JwtAlgorithm::Rs512,
    JwtAlgorithm::Es256,
    JwtAlgorithm::Es384,
];

/// One single-line field of the three forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormFieldId {
    DigestUsername,
    DigestPassword,
    DigestRealm,
    DigestNonce,
    DigestQop,
    SigV4AccessKey,
    SigV4SecretKey,
    SigV4SessionToken,
    SigV4Region,
    SigV4Service,
    JwtSecret,
    JwtHeaderPrefix,
}

impl FormFieldId {
    const ALL: [FormFieldId; 12] = [
        FormFieldId::DigestUsername,
        FormFieldId::DigestPassword,
        FormFieldId::DigestRealm,
        FormFieldId::DigestNonce,
        FormFieldId::DigestQop,
        FormFieldId::SigV4AccessKey,
        FormFieldId::SigV4SecretKey,
        FormFieldId::SigV4SessionToken,
        FormFieldId::SigV4Region,
        FormFieldId::SigV4Service,
        FormFieldId::JwtSecret,
        FormFieldId::JwtHeaderPrefix,
    ];

    /// Whether the field holds a credential: masked by default, with a reveal toggle.
    pub(crate) fn is_secret(self) -> bool {
        matches!(
            self,
            FormFieldId::DigestPassword
                | FormFieldId::SigV4SecretKey
                | FormFieldId::SigV4SessionToken
                | FormFieldId::JwtSecret
        )
    }

    /// The row's selector key, unique within one form.
    pub(crate) fn key(self) -> &'static str {
        match self {
            FormFieldId::DigestUsername => "username",
            FormFieldId::DigestPassword => "password",
            FormFieldId::DigestRealm => "realm",
            FormFieldId::DigestNonce => "nonce",
            FormFieldId::DigestQop => "qop",
            FormFieldId::SigV4AccessKey => "access-key",
            FormFieldId::SigV4SecretKey => "secret-key",
            FormFieldId::SigV4SessionToken => "session-token",
            FormFieldId::SigV4Region => "region",
            FormFieldId::SigV4Service => "service",
            FormFieldId::JwtSecret => "secret",
            FormFieldId::JwtHeaderPrefix => "prefix",
        }
    }

    /// The row's name in the label column.
    fn label(self) -> &'static str {
        match self {
            FormFieldId::DigestUsername => "Username",
            FormFieldId::DigestPassword => "Password",
            FormFieldId::DigestRealm => "Realm",
            FormFieldId::DigestNonce => "Nonce",
            FormFieldId::DigestQop => "qop",
            FormFieldId::SigV4AccessKey => "Access key",
            FormFieldId::SigV4SecretKey => "Secret key",
            FormFieldId::SigV4SessionToken => "Session token",
            FormFieldId::SigV4Region => "Region",
            FormFieldId::SigV4Service => "Service",
            FormFieldId::JwtSecret => "Secret or key",
            FormFieldId::JwtHeaderPrefix => "Prefix",
        }
    }

    /// What the empty field suggests.
    fn placeholder(self) -> &'static str {
        match self {
            FormFieldId::DigestUsername => "Username",
            FormFieldId::DigestPassword => "Password, e.g. {{password}}",
            FormFieldId::DigestRealm => "From the server's challenge",
            FormFieldId::DigestNonce => "From the server's challenge",
            FormFieldId::DigestQop => "auth",
            FormFieldId::SigV4AccessKey => "AKIA…",
            FormFieldId::SigV4SecretKey => "Secret key, e.g. {{aws_secret_key}}",
            FormFieldId::SigV4SessionToken => "Optional, for temporary credentials",
            FormFieldId::SigV4Region => "us-east-1",
            FormFieldId::SigV4Service => "execute-api",
            FormFieldId::JwtSecret => "Secret or PEM private key, e.g. {{jwt_key}}",
            FormFieldId::JwtHeaderPrefix => "Bearer",
        }
    }
}

/// One multi-line field of the JWT form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormAreaId {
    JwtPayload,
    JwtHeader,
}

/// One dropdown of the three forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormPickerId {
    DigestAlgorithm,
    JwtAlgorithm,
    JwtAddTo,
}

/// A picker entry: its label and what choosing it does to the tab.
type Choice = (
    SharedString,
    Rc<dyn Fn(&mut AuthTab, &mut Context<AuthTab>)>,
);

impl FormPickerId {
    /// What the dropdown offers, in menu order.
    fn choices(self) -> Vec<Choice> {
        match self {
            FormPickerId::DigestAlgorithm => DIGEST_ALGORITHMS
                .into_iter()
                .map(|algorithm| -> Choice {
                    (
                        SharedString::new_static(algorithm.as_str()),
                        Rc::new(move |tab, cx| tab.set_digest_algorithm(algorithm, cx)),
                    )
                })
                .collect(),
            FormPickerId::JwtAlgorithm => JWT_ALGORITHMS
                .into_iter()
                .map(|algorithm| -> Choice {
                    (
                        SharedString::new_static(algorithm.as_str()),
                        Rc::new(move |tab, cx| tab.set_jwt_algorithm(algorithm, cx)),
                    )
                })
                .collect(),
            FormPickerId::JwtAddTo => [ApiKeyLocation::Header, ApiKeyLocation::Query]
                .into_iter()
                .map(|location| -> Choice {
                    (
                        SharedString::new_static(location_label(location)),
                        Rc::new(move |tab, cx| tab.set_jwt_add_to(location, cx)),
                    )
                })
                .collect(),
        }
    }

    /// The dropdown's tooltip: what it chooses.
    fn tooltip(self) -> &'static str {
        match self {
            FormPickerId::DigestAlgorithm => "The hash the Digest response uses",
            FormPickerId::JwtAlgorithm => "The algorithm the token is signed with",
            FormPickerId::JwtAddTo => "Where the token is sent",
        }
    }
}

/// A stored single-line field and the subscriptions that report its edits to the tab.
struct FormField {
    /// The field: masked for a credential.
    input: Entity<TextInput>,
    /// A credential's unmasked twin, shown instead of `input` while revealed; `None` for
    /// the other fields.
    revealed_input: Option<Entity<TextInput>>,
    /// Whether a credential field shows its value; always `false` for the others.
    revealed: bool,
    /// The reveal toggle's focus handle (a tab stop of its own).
    reveal_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl FormField {
    /// The input on screen: the twin while revealed, the field otherwise.
    fn shown(&self) -> &Entity<TextInput> {
        match &self.revealed_input {
            Some(revealed_input) if self.revealed => revealed_input,
            _ => &self.input,
        }
    }
}

/// A stored multi-line field and its subscription.
struct FormArea {
    area: Entity<TextArea>,
    _subscription: Subscription,
}

/// The state of the three forms: each kind's auth, the fields mirroring it, and the
/// open dropdown, if any.
pub(crate) struct AuthForms {
    pub(crate) digest: DigestAuth,
    pub(crate) sigv4: AwsSigV4Auth,
    pub(crate) jwt: JwtBearerAuth,
    /// One field per [`FormFieldId`], in [`FormFieldId::ALL`] order.
    fields: [FormField; FormFieldId::ALL.len()],
    payload: FormArea,
    header: FormArea,
    /// One focus handle per dropdown: the menu hands focus back to it when it closes.
    digest_algorithm_focus: FocusHandle,
    jwt_algorithm_focus: FocusHandle,
    jwt_add_to_focus: FocusHandle,
    unsigned_payload_focus: FocusHandle,
    /// The open dropdown, its menu and the menu's subscription — dropped together.
    open_picker: Option<(FormPickerId, Entity<ContextMenu>, Subscription)>,
    /// The JWT payload's and custom header's JSON errors, as the send would word them.
    payload_error: Option<SharedString>,
    header_error: Option<SharedString>,
    /// The request URL, for the host the JWT goes to.
    request_url: String,
    /// The scopes the fields highlight and the URL resolves against.
    scopes: Arc<ScopeStack>,
    jwt_target_host: TargetHost,
}

impl AuthForms {
    /// Empty forms for a tab editing `request`; [`AuthTab::new`] seeds the kind it opens
    /// with afterwards.
    pub(crate) fn new(
        request: &HttpRequest,
        window: &mut Window,
        cx: &mut Context<AuthTab>,
    ) -> Self {
        let fields = FormFieldId::ALL.map(|id| {
            let (input, subscription) = make_field_input(id, id.is_secret(), window, cx);
            let mut subscriptions = vec![subscription];
            let revealed_input = id.is_secret().then(|| {
                let (twin, subscription) = make_field_input(id, false, window, cx);
                subscriptions.push(subscription);
                twin
            });
            FormField {
                input,
                revealed_input,
                revealed: false,
                reveal_focus: cx.focus_handle().tab_stop(true),
                _subscriptions: subscriptions,
            }
        });
        let mut forms = Self {
            digest: DigestAuth::default(),
            sigv4: AwsSigV4Auth::default(),
            jwt: JwtBearerAuth::default(),
            fields,
            payload: make_area(FormAreaId::JwtPayload, window, cx),
            header: make_area(FormAreaId::JwtHeader, window, cx),
            digest_algorithm_focus: cx.focus_handle().tab_stop(true),
            jwt_algorithm_focus: cx.focus_handle().tab_stop(true),
            jwt_add_to_focus: cx.focus_handle().tab_stop(true),
            unsigned_payload_focus: cx.focus_handle().tab_stop(true),
            open_picker: None,
            payload_error: None,
            header_error: None,
            request_url: request.url.clone(),
            scopes: Arc::new(ScopeStack::new()),
            jwt_target_host: TargetHost::Unknown,
        };
        forms.refresh_target_host();
        forms
    }

    /// The input behind `id` as it is on screen.
    pub(crate) fn input(&self, id: FormFieldId) -> &Entity<TextInput> {
        self.field(id).shown()
    }

    /// The JWT payload area.
    #[cfg(test)]
    pub(crate) fn payload_area(&self) -> &Entity<TextArea> {
        &self.payload.area
    }

    /// The payload's JSON error, if the claims do not parse.
    #[cfg(test)]
    pub(crate) fn payload_error(&self) -> Option<SharedString> {
        self.payload_error.clone()
    }

    /// The JWT custom header area.
    #[cfg(test)]
    pub(crate) fn header_area(&self) -> &Entity<TextArea> {
        &self.header.area
    }

    /// The custom header's error, if it does not parse or conflicts.
    #[cfg(test)]
    pub(crate) fn header_error(&self) -> Option<SharedString> {
        self.header_error.clone()
    }

    /// The host the JWT is sent to, when the request URL names one.
    #[cfg(test)]
    pub(crate) fn jwt_target_host(&self) -> Option<String> {
        match &self.jwt_target_host {
            TargetHost::Host(host) => Some(host.clone()),
            TargetHost::Secret | TargetHost::Unknown => None,
        }
    }

    /// Whether one of the forms' dropdowns is open.
    #[cfg(test)]
    pub(crate) fn is_picker_open(&self) -> bool {
        self.open_picker.is_some()
    }

    /// The credential values the REQ-VAR-SHARE-03 nudge checks for literal text.
    pub(crate) fn secret_values(&self) -> [Option<&str>; 4] {
        [
            Some(self.digest.password.as_str()),
            Some(self.sigv4.secret_key.as_str()),
            self.sigv4.session_token.as_deref(),
            Some(self.jwt.secret_or_key.as_str()),
        ]
    }

    /// Seed the Digest form from an opened request.
    pub(crate) fn seed_digest(&mut self, auth: &DigestAuth, cx: &mut Context<AuthTab>) {
        self.digest = auth.clone();
        self.fill_all(cx);
    }

    /// Seed the SigV4 form from an opened request.
    pub(crate) fn seed_sigv4(&mut self, auth: &AwsSigV4Auth, cx: &mut Context<AuthTab>) {
        self.sigv4 = auth.clone();
        self.fill_all(cx);
    }

    /// Seed the JWT form from an opened request.
    pub(crate) fn seed_jwt(&mut self, auth: &JwtBearerAuth, cx: &mut Context<AuthTab>) {
        self.jwt = auth.clone();
        self.fill_all(cx);
    }

    /// Fill every field from the canonical state, every credential masked again. The
    /// fields' echoes compare equal to it and change nothing.
    pub(crate) fn fill_all(&mut self, cx: &mut Context<AuthTab>) {
        self.mask_all(cx);
        for id in FormFieldId::ALL {
            self.fill_field(id, cx);
        }
        let payload = self.jwt.payload.clone();
        self.payload
            .area
            .update(cx, |area, cx| area.set_text(&payload, cx));
        let header = header_text(&self.jwt);
        self.header
            .area
            .update(cx, |area, cx| area.set_text(&header, cx));
        self.recheck_jwt_json();
        self.refresh_highlights(cx);
    }

    /// Store the scopes, re-highlight every field and re-resolve the JWT's host.
    pub(crate) fn set_scopes(&mut self, scopes: Arc<ScopeStack>, cx: &mut Context<AuthTab>) {
        self.scopes = scopes;
        self.refresh_target_host();
        self.refresh_highlights(cx);
    }

    /// Re-highlight every field's `{{variables}}` (REQ-VAR-03).
    pub(crate) fn refresh_highlights(&self, cx: &mut Context<AuthTab>) {
        for field in &self.fields {
            for input in std::iter::once(&field.input).chain(&field.revealed_input) {
                variable_highlight::apply_to_input(input, &self.scopes, cx);
            }
        }
        for area in [&self.payload.area, &self.header.area] {
            variable_highlight::apply_to_area(area, &self.scopes, cx);
        }
    }

    /// The help column's first paragraph for one of the three kinds.
    pub(crate) fn help(auth_type: AuthType) -> Option<&'static str> {
        match auth_type {
            AuthType::Digest => Some(
                "Pustman answers the server's Digest challenge with the username and \
                 password when you send the request. Realm, nonce and qop pre-fill what \
                 the challenge normally names.",
            ),
            AuthType::AwsSigV4 => Some(
                "Pustman signs the request with AWS Signature Version 4 when you send it, \
                 from the access key, secret key, region and service.",
            ),
            AuthType::JwtBearer => Some(
                "Pustman signs a JWT from the payload with the chosen algorithm when you \
                 send the request, and adds it to the header or query parameter you \
                 choose.",
            ),
            _ => None,
        }
    }

    /// The form rows of one of the three kinds; empty for any other type.
    pub(crate) fn render_rows(
        &self,
        auth_type: AuthType,
        picker: &VariablePicker,
        cx: &mut Context<AuthTab>,
    ) -> Vec<AnyElement> {
        match auth_type {
            AuthType::Digest => self.digest_rows(picker, cx),
            AuthType::AwsSigV4 => self.sigv4_rows(picker, cx),
            AuthType::JwtBearer => self.jwt_rows(picker, cx),
            _ => Vec::new(),
        }
    }

    fn digest_rows(&self, picker: &VariablePicker, cx: &mut Context<AuthTab>) -> Vec<AnyElement> {
        vec![
            self.render_field(FormFieldId::DigestUsername, picker, cx),
            self.render_field(FormFieldId::DigestPassword, picker, cx),
            form_row(
                Some(("algorithm", "Algorithm")),
                self.render_picker(
                    FormPickerId::DigestAlgorithm,
                    self.digest.algorithm.as_str(),
                    cx,
                ),
                None,
                cx,
            ),
            self.render_field(FormFieldId::DigestRealm, picker, cx),
            self.render_field(FormFieldId::DigestNonce, picker, cx),
            self.render_field(FormFieldId::DigestQop, picker, cx),
        ]
    }

    fn sigv4_rows(&self, picker: &VariablePicker, cx: &mut Context<AuthTab>) -> Vec<AnyElement> {
        let state = if self.sigv4.unsigned_payload() {
            ToggleState::Selected
        } else {
            ToggleState::Unselected
        };
        let tab = cx.weak_entity();
        let unsigned = Toggle::new(
            ElementId::Name(SharedString::new_static("auth-unsigned-payload")),
            "Unsigned payload (for S3 file uploads)",
            state,
        )
        .focus_handle(self.unsigned_payload_focus.clone())
        .on_change(move |state, _window, cx| {
            if tab
                .update(cx, |tab, cx| {
                    tab.set_sigv4_unsigned_payload(state.is_selected(), cx);
                })
                .is_err()
            {
                // The tab was dropped between click and callback; nothing to edit.
            }
        })
        .into_any_element();
        vec![
            self.render_field(FormFieldId::SigV4AccessKey, picker, cx),
            self.render_field(FormFieldId::SigV4SecretKey, picker, cx),
            self.render_field(FormFieldId::SigV4SessionToken, picker, cx),
            self.render_field(FormFieldId::SigV4Region, picker, cx),
            self.render_field(FormFieldId::SigV4Service, picker, cx),
            form_row(Some(("unsigned-payload", "Payload")), unsigned, None, cx),
        ]
    }

    fn jwt_rows(&self, picker: &VariablePicker, cx: &mut Context<AuthTab>) -> Vec<AnyElement> {
        let mut rows = vec![
            form_row(
                Some(("sent-to", "Sent to")),
                self.render_target_host(),
                None,
                cx,
            ),
            form_row(
                Some(("algorithm", "Algorithm")),
                self.render_picker(FormPickerId::JwtAlgorithm, self.jwt.algorithm.as_str(), cx),
                None,
                cx,
            ),
            self.render_field(FormFieldId::JwtSecret, picker, cx),
            form_row(
                Some(("payload", "Payload")),
                framed_area(&self.payload.area, PAYLOAD_HEIGHT_PX, cx),
                self.payload_error
                    .clone()
                    .map(|error| json_error("auth-payload-error", error, cx)),
                cx,
            ),
            form_row(
                Some(("header", "Header")),
                framed_area(&self.header.area, HEADER_HEIGHT_PX, cx),
                Some(match self.header_error.clone() {
                    Some(error) => json_error("auth-header-error", error, cx),
                    None => Label::new(SharedString::new_static(
                        "Optional JSON fields added to the token's header, e.g. {\"kid\": \"…\"}.",
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .into_any_element(),
                }),
                cx,
            ),
            form_row(
                Some(("add-to", "Add to")),
                self.render_picker(FormPickerId::JwtAddTo, location_label(self.jwt.add_to), cx),
                None,
                cx,
            ),
        ];
        if self.jwt.add_to == ApiKeyLocation::Header {
            rows.push(self.render_field(FormFieldId::JwtHeaderPrefix, picker, cx));
        }
        rows
    }

    /// The host line of the JWT form: where the token goes.
    fn render_target_host(&self) -> AnyElement {
        render_sent_to("auth-jwt-sent-to", &self.jwt_target_host)
    }

    /// One labelled single-line field; a credential adds its reveal toggle.
    fn render_field(
        &self,
        id: FormFieldId,
        picker: &VariablePicker,
        cx: &mut Context<AuthTab>,
    ) -> AnyElement {
        let field = self.field(id);
        // The reveal toggle sits inside the field's frame, so secret rows line up with
        // every other row.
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
                        tab.forms.set_revealed(id, !revealed, cx);
                        cx.notify();
                    })),
                )
                .into_any_element()
        });
        // A credential also wears "Use variable", beside its reveal toggle.
        let trailing = id.is_secret().then(|| {
            h_flex()
                .gap(DynamicSpacing::Base01.rems(cx))
                .child(picker.render(CredentialSlot::Form(id), cx))
                .children(reveal)
                .into_any_element()
        });
        let control = framed_input(&field.input, trailing, cx);
        form_row(Some((id.key(), id.label())), control, None, cx)
    }

    /// A dropdown trigger showing `current`, with its menu floating under it while open.
    fn render_picker(
        &self,
        id: FormPickerId,
        current: &'static str,
        cx: &mut Context<AuthTab>,
    ) -> AnyElement {
        let focus = self.picker_focus(id).clone();
        let menu = self
            .open_picker
            .as_ref()
            .filter(|(open, _, _)| *open == id)
            .map(|(_, menu, _)| menu.clone());
        let open = menu.is_some();
        h_flex()
            .relative()
            .child(
                Button::new(ElementId::from(&focus), SharedString::new_static(current))
                    .size(ButtonSize::Medium)
                    .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
                    // Hidden while its own menu is open.
                    .tooltip(Tooltip::text(id.tooltip()).hidden(open))
                    .focus_handle(focus)
                    .on_click(cx.listener(move |tab, _event, window, cx| {
                        tab.forms.open_picker(id, window, cx);
                    })),
            )
            .children(floating_menu(&menu, px_to_rems(CONTROL_HEIGHT_PX), cx))
            .into_any_element()
    }

    /// Open `id`'s menu under its trigger.
    fn open_picker(&mut self, id: FormPickerId, window: &mut Window, cx: &mut Context<AuthTab>) {
        if self.open_picker.is_some() {
            return;
        }
        let tab = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            for (label, choose) in id.choices() {
                let tab = tab.clone();
                menu = menu.entry(label, move |_event, _window, cx| {
                    if tab.update(cx, |tab, cx| choose(tab, cx)).is_err() {
                        // The tab was dropped while the menu was open; nothing to edit.
                    }
                });
            }
            menu
        });
        let subscription = cx.subscribe_in(
            &menu,
            window,
            move |tab: &mut AuthTab, _menu, event: &ContextMenuEvent, window, cx| {
                if *event != ContextMenuEvent::Dismissed {
                    return;
                }
                tab.forms.open_picker = None;
                window.focus(tab.forms.picker_focus(id), cx);
                cx.notify();
            },
        );
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.open_picker = Some((id, menu, subscription));
        cx.notify();
    }

    fn picker_focus(&self, id: FormPickerId) -> &FocusHandle {
        match id {
            FormPickerId::DigestAlgorithm => &self.digest_algorithm_focus,
            FormPickerId::JwtAlgorithm => &self.jwt_algorithm_focus,
            FormPickerId::JwtAddTo => &self.jwt_add_to_focus,
        }
    }

    /// Show or mask a credential field: swap the masked field and its unmasked twin, the
    /// one coming on screen filled from the canonical value first.
    fn set_revealed(&mut self, id: FormFieldId, revealed: bool, cx: &mut Context<AuthTab>) {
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

    /// Mask every credential field again — on a type switch and a (re)seed, so a value
    /// revealed once never stays in clear behind the user's back.
    pub(crate) fn mask_all(&mut self, cx: &mut Context<AuthTab>) {
        for id in FormFieldId::ALL {
            if self.fields[id as usize].revealed {
                self.set_revealed(id, false, cx);
            }
        }
    }

    /// Fill the field on screen for `id` from the canonical value.
    fn fill_field(&self, id: FormFieldId, cx: &mut Context<AuthTab>) {
        let text = self.field_value(id).unwrap_or_default().to_owned();
        let input = self.input(id).clone();
        input.update(cx, |input, cx| input.set_text(&text, cx));
        variable_highlight::apply_to_input(&input, &self.scopes, cx);
    }

    fn field(&self, id: FormFieldId) -> &FormField {
        // `fields` is built from `FormFieldId::ALL` in declaration order, so an id's
        // discriminant is its slot in the fixed-size array.
        &self.fields[id as usize]
    }

    /// The canonical value behind `id`.
    fn field_value(&self, id: FormFieldId) -> Option<&str> {
        match id {
            FormFieldId::DigestUsername => Some(&self.digest.username),
            FormFieldId::DigestPassword => Some(&self.digest.password),
            FormFieldId::DigestRealm => self.digest.realm.as_deref(),
            FormFieldId::DigestNonce => self.digest.nonce.as_deref(),
            FormFieldId::DigestQop => self.digest.qop.as_deref(),
            FormFieldId::SigV4AccessKey => Some(&self.sigv4.access_key),
            FormFieldId::SigV4SecretKey => Some(&self.sigv4.secret_key),
            FormFieldId::SigV4SessionToken => self.sigv4.session_token.as_deref(),
            FormFieldId::SigV4Region => Some(&self.sigv4.region),
            FormFieldId::SigV4Service => Some(&self.sigv4.service),
            FormFieldId::JwtSecret => Some(&self.jwt.secret_or_key),
            FormFieldId::JwtHeaderPrefix => Some(&self.jwt.header_prefix),
        }
    }

    /// Store an edited field; whether anything changed. An optional field stores
    /// absence, not an empty string.
    fn set_field_value(&mut self, id: FormFieldId, text: String) -> bool {
        if self.field_value(id).unwrap_or_default() == text {
            return false;
        }
        let optional = (!text.is_empty()).then(|| text.clone());
        match id {
            FormFieldId::DigestUsername => self.digest.username = text,
            FormFieldId::DigestPassword => self.digest.password = text,
            FormFieldId::DigestRealm => self.digest.realm = optional,
            FormFieldId::DigestNonce => self.digest.nonce = optional,
            FormFieldId::DigestQop => self.digest.qop = optional,
            FormFieldId::SigV4AccessKey => self.sigv4.access_key = text,
            FormFieldId::SigV4SecretKey => self.sigv4.secret_key = text,
            FormFieldId::SigV4SessionToken => self.sigv4.session_token = optional,
            FormFieldId::SigV4Region => self.sigv4.region = text,
            FormFieldId::SigV4Service => self.sigv4.service = text,
            FormFieldId::JwtSecret => self.jwt.secret_or_key = text,
            FormFieldId::JwtHeaderPrefix => self.jwt.header_prefix = text,
        }
        true
    }

    /// Store an edited area; whether anything changed.
    fn set_area_value(&mut self, id: FormAreaId, text: String) -> bool {
        match id {
            FormAreaId::JwtPayload => {
                if self.jwt.payload == text {
                    return false;
                }
                self.jwt.payload = text;
            }
            FormAreaId::JwtHeader => {
                if header_text(&self.jwt) == text {
                    return false;
                }
                if text.trim().is_empty() {
                    self.jwt.extra.remove(JWT_HEADER_FIELD);
                } else {
                    self.jwt
                        .extra
                        .insert(JWT_HEADER_FIELD.to_owned(), Value::String(text));
                }
            }
        }
        self.recheck_jwt_json();
        true
    }

    /// Re-check the JWT payload and custom header through the signer (module docs).
    fn recheck_jwt_json(&mut self) {
        let mut probe = self.jwt.clone();
        probe.secret_or_key.clear();
        probe.payload = blank_variables(&probe.payload);
        if let Some(Value::String(header)) = probe.extra.get_mut(JWT_HEADER_FIELD) {
            *header = blank_variables(header);
        }
        self.payload_error = None;
        self.header_error = None;
        let Err(error) = jwt::sign(&probe) else {
            return;
        };
        match error {
            JwtError::InvalidPayload { .. } | JwtError::PayloadNotObject { .. } => {
                self.payload_error = Some(SharedString::from(error.to_string()));
            }
            // An empty payload is a form not filled in yet: the send reports it.
            JwtError::EmptyPayload => {}
            // The probe got past the claims, so this error is the header's or the
            // probe's own missing key.
            other => {
                self.header_error = header_error(other);
                return;
            }
        }
        // The signer stopped at the claims and never read the header: check the header
        // on its own, behind claims that always parse.
        probe.payload = "{}".to_owned();
        if let Err(error) = jwt::sign(&probe) {
            self.header_error = header_error(error);
        }
    }

    /// Point the JWT host line at a new request URL.
    fn set_request_url(&mut self, url: &str) {
        self.request_url = url.to_owned();
        self.refresh_target_host();
    }

    fn refresh_target_host(&mut self) {
        self.jwt_target_host = target_host(&self.request_url, &self.scopes);
    }
}

impl AuthTab {
    /// Choose the Digest hash — the algorithm dropdown's entries run here.
    pub fn set_digest_algorithm(&mut self, algorithm: DigestAlgorithm, cx: &mut Context<Self>) {
        if self.forms.digest.algorithm != algorithm {
            self.forms.digest.algorithm = algorithm;
            self.forms_edited(cx);
        }
    }

    /// Choose the JWT signing algorithm — the algorithm dropdown's entries run here.
    pub fn set_jwt_algorithm(&mut self, algorithm: JwtAlgorithm, cx: &mut Context<Self>) {
        if self.forms.jwt.algorithm != algorithm {
            self.forms.jwt.algorithm = algorithm;
            // A custom header's `alg` may now disagree with the choice.
            self.forms.recheck_jwt_json();
            self.forms_edited(cx);
        }
    }

    /// Send the JWT in a header or the query string.
    pub fn set_jwt_add_to(&mut self, location: ApiKeyLocation, cx: &mut Context<Self>) {
        if self.forms.jwt.add_to != location {
            self.forms.jwt.add_to = location;
            self.forms_edited(cx);
        }
    }

    /// Sign `UNSIGNED-PAYLOAD` instead of the body's hash.
    pub fn set_sigv4_unsigned_payload(&mut self, unsigned: bool, cx: &mut Context<Self>) {
        if self.forms.sigv4.unsigned_payload() != unsigned {
            self.forms.sigv4.set_unsigned_payload(unsigned);
            self.forms_edited(cx);
        }
    }

    /// The request URL changed: the JWT form's host line follows it.
    pub fn set_request_url(&mut self, url: &str, cx: &mut Context<Self>) {
        self.forms.set_request_url(url);
        cx.notify();
    }

    /// A form field was edited (or echoed a programmatic fill, compared into a no-op).
    fn on_form_field_changed(
        &mut self,
        id: FormFieldId,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        // Only the input on screen edits: the hidden twin of a credential is refilled
        // from the canonical value before it shows, and its echo must not write back.
        if self.forms.input(id) != input {
            return;
        }
        let input = input.clone();
        variable_highlight::apply_to_input(&input, &self.forms.scopes, cx);
        let text = input.read(cx).text();
        if self.forms.set_field_value(id, text) {
            self.forms_edited(cx);
        }
    }

    /// A JWT area was edited.
    fn on_form_area_changed(
        &mut self,
        id: FormAreaId,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let area = match id {
            FormAreaId::JwtPayload => self.forms.payload.area.clone(),
            FormAreaId::JwtHeader => self.forms.header.area.clone(),
        };
        variable_highlight::apply_to_area(&area, &self.forms.scopes, cx);
        let text = area.read(cx).text();
        if self.forms.set_area_value(id, text) {
            self.forms_edited(cx);
        }
    }
}

/// Build one stored single-line field, masked or not, and wire its edits to the tab.
fn make_field_input(
    id: FormFieldId,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<AuthTab>,
) -> (Entity<TextInput>, Subscription) {
    let input = make_input(id.label(), id.placeholder(), masked, window, cx);
    let subscription = cx.subscribe_in(&input, window, move |tab, input, event, _window, cx| {
        tab.on_form_field_changed(id, input, event, cx);
    });
    (input, subscription)
}

/// Build one stored JWT area and wire its edits to the tab.
fn make_area(id: FormAreaId, window: &mut Window, cx: &mut Context<AuthTab>) -> FormArea {
    let area = cx.new(|cx| TextArea::new(window, cx));
    area.read(cx).focus_handle(cx).tab_stop(true);
    let subscription = cx.subscribe_in(&area, window, move |tab, _area, event, _window, cx| {
        tab.on_form_area_changed(id, event, cx);
    });
    FormArea {
        area,
        _subscription: subscription,
    }
}

/// A multi-line area in the frame the single-line fields wear.
fn framed_area(area: &Entity<TextArea>, height_px: f32, cx: &App) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .h(px_to_rems(height_px))
        .border_1()
        .border_color(cx.theme().colors().border)
        .rounded_sm()
        .child(area.clone())
        .into_any_element()
}

/// A JSON error under its area: an icon and the signer's own words (never only colour).
fn json_error(selector: &'static str, error: SharedString, cx: &App) -> AnyElement {
    h_flex()
        .id(ElementId::Name(SharedString::new_static(selector)))
        .debug_selector(move || selector.to_string())
        .role(Role::Status)
        .aria_label(error.clone())
        .min_w_0()
        .items_start()
        .gap(DynamicSpacing::Base02.rems(cx))
        .child(
            Icon::new(IconName::CircleAlert)
                .size(IconSize::Small)
                .color(Color::Error),
        )
        .child(wrapping(
            Label::new(error).size(LabelSize::Small).color(Color::Error),
        ))
        .into_any_element()
}

/// The signer's error as the header area shows it — `None` for an error that is not the
/// header's (the probe's own missing key).
fn header_error(error: JwtError) -> Option<SharedString> {
    match error {
        JwtError::InvalidHeader { .. }
        | JwtError::HeaderNotObject
        | JwtError::HeaderTypNotString
        | JwtError::HeaderAlgorithmConflict { .. } => Some(SharedString::from(error.to_string())),
        _ => None,
    }
}

/// The custom header as the area shows it: Postman keeps it as JSON text or as an object.
fn header_text(auth: &JwtBearerAuth) -> String {
    match auth.extra.get(JWT_HEADER_FIELD) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// `text` with every `{{variable}}` blanked to a `0` padded to the same length, so the
/// JSON check neither trips on a reference nor shifts the columns it reports.
fn blank_variables(text: &str) -> String {
    let scopes = ScopeStack::new();
    let mut blanked = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in spans(text, &scopes) {
        blanked.push_str(text.get(cursor..span.range.start).unwrap_or_default());
        // Bytes, not characters: serde_json counts its columns in bytes.
        let width = span.range.len();
        blanked.push('0');
        blanked.extend(std::iter::repeat_n(' ', width.saturating_sub(1)));
        cursor = span.range.end;
    }
    blanked.push_str(text.get(cursor..).unwrap_or_default());
    blanked
}

/// The text a host line shows for `host`, and its color.
pub(crate) fn sent_to_line(host: &TargetHost) -> (SharedString, Color) {
    match host {
        TargetHost::Host(host) => (SharedString::from(host.clone()), Color::Default),
        TargetHost::Secret => (
            SharedString::new_static("Host hidden: the URL uses a secret variable."),
            Color::Muted,
        ),
        TargetHost::Unknown => (
            SharedString::new_static("Set a full URL to see which host receives this."),
            Color::Muted,
        ),
    }
}

/// A "Sent to" line: the host a credential goes to, truncated with the full host in its
/// tooltip — or why it cannot be named. The JWT form's and the OAuth 2.0 form's.
pub(crate) fn render_sent_to(id: &'static str, host: &TargetHost) -> AnyElement {
    let (text, color) = sent_to_line(host);
    h_flex()
        .id(ElementId::Name(SharedString::new_static(id)))
        .debug_selector(move || id.to_string())
        .h(px_to_rems(CONTROL_HEIGHT_PX))
        .items_center()
        .min_w_0()
        .child(Label::new(text.clone()).color(color).truncate())
        .tooltip(Tooltip::text(text).builder())
        .into_any_element()
}

/// What a host line can say about where a credential goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TargetHost {
    /// The resolved URL's host.
    Host(String),
    /// The URL resolves through a secret variable, whose value must not reach the screen.
    Secret,
    /// The URL does not resolve or parse to one with a host.
    Unknown,
}

/// The host `url` sends to once resolved against `scopes`.
pub(crate) fn target_host(url: &str, scopes: &ScopeStack) -> TargetHost {
    let Ok(resolved) = variables::resolve(url, scopes, &mut DynamicValues::new()) else {
        return TargetHost::Unknown;
    };
    if !resolved.secrets_used.is_empty() {
        return TargetHost::Secret;
    }
    ResolvedRequest::new(
        Method::Get,
        resolved.text.trim(),
        Vec::new(),
        RequestBody::None,
        SendSettings::default(),
    )
    .ok()
    .and_then(|request| request.url.host_str().map(str::to_owned))
    .map_or(TargetHost::Unknown, TargetHost::Host)
}

#[cfg(test)]
#[path = "auth_forms_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "auth_forms_jwt_menu_tests.rs"]
mod jwt_menu_tests;
