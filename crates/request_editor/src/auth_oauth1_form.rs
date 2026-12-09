//! The Auth tab's OAuth 1.0 form (REQ-HTTP-06): the signature method, the consumer
//! and access credentials, the realm and where the `oauth_*` parameters go — on the
//! label-column grid `auth_tab` lays every row on, each field taking `{{variable}}`
//! references. `http_engine::apply_oauth1` signs at send time with a fresh nonce and
//! timestamp.
//!
//! The canonical state is the model's [`OAuth1Auth`]: the inputs mirror it and an
//! input's echo of a programmatic fill is compared against it into a no-op (the
//! `auth_tab` fields' rule). Fields the form does not show (version, nonce, timestamp,
//! callback, verifier, body hash, `extra`) are kept as imported, so an import
//! round-trips.
//!
//! `Decision:` the consumer secret and token secret are masked and wear "Use variable"
//!, as the design board draws them; unlike the `auth_forms` credentials they have
//! no reveal toggle — the board shows none, and a signing secret is never something the
//! user needs to read back. A secret that is one `{{name}}` reference shows in clear
//! (`make_input`'s rule).
//!
//! `Decision:` the access token shows in clear. RFC 5849 does not treat it as a secret
//! (it travels in every request; only the token secret signs), so the form does not mask
//! it. It is still masked on the wire log, in History, the Console and HAR, as defence
//! in depth.

use std::sync::Arc;

use api_model::{OAuth1Auth, OAuth1Placement, OAuth1SignatureMethod};
use gpui::{
    AnyElement, Context, ElementId, Entity, FocusHandle, IntoElement, ParentElement, SharedString,
    Subscription, Window,
};
use text_input::{TextInput, TextInputEvent};
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use variables::ScopeStack;

use crate::auth_tab::{AuthTab, CONTROL_HEIGHT_PX, form_row, framed_input, make_input};
use crate::variable_highlight;
use crate::variable_picker::{CredentialSlot, VariablePicker};

/// The signature methods the engine signs with, in menu order.
const SIGNATURE_METHODS: [OAuth1SignatureMethod; 3] = [
    OAuth1SignatureMethod::HmacSha1,
    OAuth1SignatureMethod::HmacSha256,
    OAuth1SignatureMethod::Plaintext,
];

/// Where the parameters can go, in menu order.
const PLACEMENTS: [OAuth1Placement; 3] = [
    OAuth1Placement::Header,
    OAuth1Placement::Query,
    OAuth1Placement::Body,
];

/// The note under the fields: what every send does.
pub const OAUTH1_NOTE: &str = "Fresh nonce + timestamp on every send. Signature and secrets are \
                               masked in History, Console and HAR.";

/// One single-line field of the form, in row order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OAuth1FieldId {
    ConsumerKey,
    ConsumerSecret,
    Token,
    TokenSecret,
    Realm,
}

impl OAuth1FieldId {
    pub(crate) const ALL: [OAuth1FieldId; 5] = [
        OAuth1FieldId::ConsumerKey,
        OAuth1FieldId::ConsumerSecret,
        OAuth1FieldId::Token,
        OAuth1FieldId::TokenSecret,
        OAuth1FieldId::Realm,
    ];

    /// Whether the field holds a signing secret: masked, with "Use variable".
    pub(crate) fn is_secret(self) -> bool {
        matches!(
            self,
            OAuth1FieldId::ConsumerSecret | OAuth1FieldId::TokenSecret
        )
    }

    /// The row's selector key, unique within the form.
    pub(crate) fn key(self) -> &'static str {
        match self {
            OAuth1FieldId::ConsumerKey => "consumer-key",
            OAuth1FieldId::ConsumerSecret => "consumer-secret",
            OAuth1FieldId::Token => "access-token",
            OAuth1FieldId::TokenSecret => "token-secret",
            OAuth1FieldId::Realm => "oauth1-realm",
        }
    }

    fn label(self) -> &'static str {
        match self {
            OAuth1FieldId::ConsumerKey => "Consumer key",
            OAuth1FieldId::ConsumerSecret => "Consumer secret",
            OAuth1FieldId::Token => "Access token",
            OAuth1FieldId::TokenSecret => "Token secret",
            OAuth1FieldId::Realm => "Realm",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            OAuth1FieldId::ConsumerKey => "{{consumer_key}}",
            OAuth1FieldId::ConsumerSecret => "{{consumer_secret}}",
            OAuth1FieldId::Token => "Optional, e.g. {{oauth_token}}",
            OAuth1FieldId::TokenSecret => "Optional, e.g. {{token_secret}}",
            OAuth1FieldId::Realm => "Optional",
        }
    }
}

/// One dropdown of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OAuth1PickerId {
    Signature,
    AddTo,
}

/// What the "Add to" dropdown names a placement.
pub(crate) fn placement_label(placement: OAuth1Placement) -> &'static str {
    match placement {
        OAuth1Placement::Header => "Header",
        OAuth1Placement::Query => "Query parameter",
        OAuth1Placement::Body => "Request body",
    }
}

struct Field {
    input: Entity<TextInput>,
    _subscription: Subscription,
}

/// The OAuth 1.0 form's state.
pub(crate) struct OAuth1Form {
    pub(crate) auth: OAuth1Auth,
    /// One field per [`OAuth1FieldId`], in [`OAuth1FieldId::ALL`] order.
    fields: [Field; OAuth1FieldId::ALL.len()],
    signature_focus: FocusHandle,
    add_to_focus: FocusHandle,
    open_picker: Option<(OAuth1PickerId, Entity<ContextMenu>, Subscription)>,
    scopes: Arc<ScopeStack>,
}

impl OAuth1Form {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<AuthTab>) -> Self {
        let fields = OAuth1FieldId::ALL.map(|id| {
            let input = make_input(id.label(), id.placeholder(), id.is_secret(), window, cx);
            let subscription =
                cx.subscribe_in(&input, window, move |tab, _input, event, _window, cx| {
                    tab.on_oauth1_field_changed(id, event, cx);
                });
            Field {
                input,
                _subscription: subscription,
            }
        });
        Self {
            auth: OAuth1Auth::default(),
            fields,
            signature_focus: cx.focus_handle().tab_stop(true),
            add_to_focus: cx.focus_handle().tab_stop(true),
            open_picker: None,
            scopes: Arc::new(ScopeStack::new()),
        }
    }

    /// The input behind `id`.
    pub(crate) fn input(&self, id: OAuth1FieldId) -> &Entity<TextInput> {
        // Built from `ALL` in declaration order: the discriminant is the slot.
        &self.fields[id as usize].input
    }

    /// The signature dropdown's focus handle, the first stop of the form.
    #[cfg(test)]
    pub(crate) fn signature_focus(&self) -> &FocusHandle {
        &self.signature_focus
    }

    /// The "Add to" dropdown's focus handle, the form's last stop.
    #[cfg(test)]
    pub(crate) fn add_to_focus(&self) -> &FocusHandle {
        &self.add_to_focus
    }

    /// The credential values the REQ-VAR-SHARE-03 nudge checks for literal text.
    pub(crate) fn secret_values(&self) -> [Option<&str>; 2] {
        [
            Some(self.auth.consumer_secret.as_str()),
            Some(self.auth.token_secret.as_str()),
        ]
    }

    /// Seed the form from an opened request's OAuth 1.0 auth.
    pub(crate) fn seed(&mut self, auth: &OAuth1Auth, cx: &mut Context<AuthTab>) {
        self.auth = auth.clone();
        for id in OAuth1FieldId::ALL {
            let text = self.field_value(id).to_owned();
            self.input(id)
                .update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.refresh_highlights(cx);
    }

    pub(crate) fn set_scopes(&mut self, scopes: Arc<ScopeStack>, cx: &mut Context<AuthTab>) {
        self.scopes = scopes;
        self.refresh_highlights(cx);
    }

    fn refresh_highlights(&self, cx: &mut Context<AuthTab>) {
        for field in &self.fields {
            variable_highlight::apply_to_input(&field.input, &self.scopes, cx);
        }
    }

    fn field_value(&self, id: OAuth1FieldId) -> &str {
        match id {
            OAuth1FieldId::ConsumerKey => &self.auth.consumer_key,
            OAuth1FieldId::ConsumerSecret => &self.auth.consumer_secret,
            OAuth1FieldId::Token => &self.auth.token,
            OAuth1FieldId::TokenSecret => &self.auth.token_secret,
            OAuth1FieldId::Realm => self.auth.realm.as_deref().unwrap_or_default(),
        }
    }

    /// Store an edited field; whether anything changed. An empty realm is absent.
    fn set_field_value(&mut self, id: OAuth1FieldId, text: String) -> bool {
        if self.field_value(id) == text {
            return false;
        }
        match id {
            OAuth1FieldId::ConsumerKey => self.auth.consumer_key = text,
            OAuth1FieldId::ConsumerSecret => self.auth.consumer_secret = text,
            OAuth1FieldId::Token => self.auth.token = text,
            OAuth1FieldId::TokenSecret => self.auth.token_secret = text,
            OAuth1FieldId::Realm => self.auth.realm = (!text.is_empty()).then_some(text),
        }
        true
    }

    fn picker_focus(&self, id: OAuth1PickerId) -> &FocusHandle {
        match id {
            OAuth1PickerId::Signature => &self.signature_focus,
            OAuth1PickerId::AddTo => &self.add_to_focus,
        }
    }

    /// The form's rows, in the design board's order.
    pub(crate) fn render_rows(
        &self,
        picker: &VariablePicker,
        cx: &mut Context<AuthTab>,
    ) -> Vec<AnyElement> {
        let signature = self.auth.signature_method.clone();
        let mut rows = vec![form_row(
            Some(("signature", "Signature")),
            self.render_picker(OAuth1PickerId::Signature, signature, cx),
            None,
            cx,
        )];
        rows.extend(
            OAuth1FieldId::ALL
                .into_iter()
                .map(|id| self.render_field(id, picker, cx)),
        );
        rows.push(form_row(
            Some(("add-to", "Add to")),
            self.render_picker(
                OAuth1PickerId::AddTo,
                placement_label(self.auth.add_to).to_string(),
                cx,
            ),
            None,
            cx,
        ));
        rows.push(form_row(
            Some(("signed-with", "Signed with")),
            div()
                .debug_selector(|| "auth-oauth1-note".to_string())
                .min_w_0()
                .child(
                    Label::new(SharedString::new_static(OAUTH1_NOTE))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
            None,
            cx,
        ));
        rows
    }

    fn render_field(
        &self,
        id: OAuth1FieldId,
        picker: &VariablePicker,
        cx: &mut Context<AuthTab>,
    ) -> AnyElement {
        let trailing = id
            .is_secret()
            .then(|| picker.render(CredentialSlot::OAuth1(id), cx));
        form_row(
            Some((id.key(), id.label())),
            framed_input(self.input(id), trailing, cx),
            None,
            cx,
        )
    }

    fn render_picker(
        &self,
        id: OAuth1PickerId,
        current: String,
        cx: &mut Context<AuthTab>,
    ) -> AnyElement {
        let focus = self.picker_focus(id).clone();
        let menu = self
            .open_picker
            .as_ref()
            .filter(|(open, _, _)| *open == id)
            .map(|(_, menu, _)| menu.clone());
        let tooltip = match id {
            OAuth1PickerId::Signature => "The method the request is signed with",
            OAuth1PickerId::AddTo => "Where the OAuth parameters are sent",
        };
        h_flex()
            .relative()
            .child(
                Button::new(ElementId::from(&focus), SharedString::from(current))
                    .size(ButtonSize::Medium)
                    .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
                    // Hidden while its own menu is open.
                    .tooltip(Tooltip::text(tooltip).hidden(menu.is_some()))
                    .focus_handle(focus)
                    .on_click(cx.listener(move |tab, _event, window, cx| {
                        tab.open_oauth1_picker(id, window, cx);
                    })),
            )
            .children(floating_menu(&menu, px_to_rems(CONTROL_HEIGHT_PX), cx))
            .into_any_element()
    }
}

impl AuthTab {
    /// Choose the OAuth 1.0 signature method — the Signature dropdown's entries run here.
    pub fn set_oauth1_signature_method(
        &mut self,
        method: OAuth1SignatureMethod,
        cx: &mut Context<Self>,
    ) {
        if self.oauth1.auth.signature_method != method.as_str() {
            self.oauth1.auth.signature_method = method.as_str().to_owned();
            self.forms_edited(cx);
        }
    }

    /// Choose where the `oauth_*` parameters go — the "Add to" dropdown's entries.
    pub fn set_oauth1_add_to(&mut self, placement: OAuth1Placement, cx: &mut Context<Self>) {
        if self.oauth1.auth.add_to != placement {
            self.oauth1.auth.add_to = placement;
            self.forms_edited(cx);
        }
    }

    /// The OAuth 1.0 form's rows.
    pub(crate) fn oauth1_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.oauth1.render_rows(&self.variable_picker, cx)
    }

    fn on_oauth1_field_changed(
        &mut self,
        id: OAuth1FieldId,
        event: &TextInputEvent,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        let input = self.oauth1.input(id).clone();
        variable_highlight::apply_to_input(&input, &self.oauth1.scopes, cx);
        let text = input.read(cx).text();
        if self.oauth1.set_field_value(id, text) {
            self.forms_edited(cx);
        }
    }

    fn open_oauth1_picker(
        &mut self,
        id: OAuth1PickerId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.oauth1.open_picker.is_some() {
            return;
        }
        let tab = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            match id {
                OAuth1PickerId::Signature => {
                    for method in SIGNATURE_METHODS {
                        let tab = tab.clone();
                        menu = menu.entry(method.as_str(), move |_event, _window, cx| {
                            if tab
                                .update(cx, |tab, cx| tab.set_oauth1_signature_method(method, cx))
                                .is_err()
                            {
                                // The tab was dropped while the menu was open.
                            }
                        });
                    }
                }
                OAuth1PickerId::AddTo => {
                    for placement in PLACEMENTS {
                        let tab = tab.clone();
                        menu =
                            menu.entry(placement_label(placement), move |_event, _window, cx| {
                                if tab
                                    .update(cx, |tab, cx| tab.set_oauth1_add_to(placement, cx))
                                    .is_err()
                                {
                                    // The tab was dropped while the menu was open.
                                }
                            });
                    }
                }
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
                tab.oauth1.open_picker = None;
                window.focus(tab.oauth1.picker_focus(id), cx);
                cx.notify();
            },
        );
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.oauth1.open_picker = Some((id, menu, subscription));
        cx.notify();
    }
}

#[cfg(test)]
#[path = "auth_oauth1_form_tests.rs"]
mod tests;
