//! "Use variable": every masked credential field of the Auth tab — Basic's
//! password, Bearer's token, an API key's value, and the Digest, SigV4, JWT and OAuth 2.0
//! secrets — carries a labelled icon button inside its frame, beside the reveal toggle,
//! that opens a menu of the variables the request can resolve. Choosing one sets the
//! field to `{{name}}`, which the field then shows in clear (a lone reference holds no
//! secret: [`variables::is_unmaskable_reference`], wired in `auth_tab::make_input`).
//!
//! The menu lists every name the request's scope stack binds, each once, read the way the
//! variable line reads it — [`ScopeStack::find`] for the winning binding and its kind,
//! [`scope_kind_of`] plus [`scope_display_name`] for its source ("Development",
//! "Global", "Collection"). It never shows a value: a secret entry carries the mask and
//! "Secret" while a value exists for it here — a local value or a keychain entry, read the
//! variable line's way and never fetched — and "no value", drawn as a warning, when none
//! does ([`AuthTab::choice_hint`]); a default entry only "Default". The list ends with "New secret variable…",
//! which opens the variables editor (`env_editor::Open`, built by name — this crate
//! cannot depend on `environment_picker`) with a new Secret row and the cursor in its key
//! field, under a ticket; the editor answers the ticket with
//! `variables::VariableCreated` once that row is saved, and the field that asked binds
//! itself to the saved name.
//!
//! `Decision:` the menu is the `ui` [`ContextMenu`] in the shared floating-menu layer,
//! hung from the control's trailing edge ([`floating_menu_at_end`]) because the control
//! sits at the end of its field — the shape of every other dropdown on this tab — not a new list widget, and the
//! one open menu lives on the tab like the type and location pickers' menus.
//!
//! On a tab the scope wire left unbound while a workspace is open, the menu
//! starts with "Connect to <workspace> to use its variables", and "New secret variable…"
//! reads "Connect to <workspace> and add a secret variable…": it connects the tab,
//! through the connect confirm, before it opens the editor (`workspace_connect`).
//!
//! `Decision:` the pending "New secret variable…" binding is one app-wide slot
//! ([`PendingBinding`]): only one variables editor is ever open, and a newer request
//! replaces an older one, whose editor's answer then carries a ticket nobody waits for.

use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, Global, SharedString,
    Subscription, WeakEntity, Window,
};
use pustman_actions::variables::VariableCreated;
use ui::components::context_menu::ContextMenuEvent;
use ui::prelude::*;
use variables::ScopeStack;

use crate::auth_forms::FormFieldId;
use crate::auth_oauth1_form::OAuth1FieldId;
use crate::auth_tab::{AuthField, AuthTab, AuthType, CONTROL_HEIGHT_PX};
use crate::oauth2_form::OAuth2FieldId;
use crate::unresolved_warning::keychain_resolves;
use crate::variable_hover::scope_kind_of;
use crate::variable_line::{NO_EDITOR_MESSAGE, build_open_variables_editor, scope_display_name};

/// The control's accessible label and tooltip.
pub(crate) const USE_VARIABLE_LABEL: &str = "Use variable";

/// The menu's last entry.
pub(crate) const NEW_SECRET_VARIABLE_LABEL: &str = "New secret variable…";

/// The kind words an entry's hint shows.
const SECRET_KIND: &str = "Secret";
const DEFAULT_KIND: &str = "Default";

/// What a secret entry shows in place of the mask when no value exists for it here —
/// no local value and nothing in the keychain: the mask would claim one.
pub const NO_VALUE_LABEL: &str = "no value";

/// One masked credential field of the Auth tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CredentialSlot {
    /// Basic's password, Bearer's token or an API key's value.
    Tab(AuthField),
    /// A Digest, SigV4 or JWT credential.
    Form(FormFieldId),
    /// An OAuth 2.0 client secret or password.
    OAuth2(OAuth2FieldId),
    /// An OAuth 1.0 consumer or token secret.
    OAuth1(OAuth1FieldId),
}

impl CredentialSlot {
    /// Every masked credential field, in no particular order.
    pub(crate) const ALL: [CredentialSlot; 11] = [
        CredentialSlot::Tab(AuthField::BasicPassword),
        CredentialSlot::Tab(AuthField::BearerToken),
        CredentialSlot::Tab(AuthField::ApiKeyValue),
        CredentialSlot::Form(FormFieldId::DigestPassword),
        CredentialSlot::Form(FormFieldId::SigV4SecretKey),
        CredentialSlot::Form(FormFieldId::SigV4SessionToken),
        CredentialSlot::Form(FormFieldId::JwtSecret),
        CredentialSlot::OAuth2(OAuth2FieldId::ClientSecret),
        CredentialSlot::OAuth2(OAuth2FieldId::Password),
        CredentialSlot::OAuth1(OAuth1FieldId::ConsumerSecret),
        CredentialSlot::OAuth1(OAuth1FieldId::TokenSecret),
    ];

    /// The control's selector and element-id key: unique among the fields one auth type
    /// shows at a time.
    pub(crate) fn key(self) -> &'static str {
        match self {
            CredentialSlot::Tab(AuthField::BasicPassword) => "password",
            CredentialSlot::Tab(AuthField::BearerToken) => "token",
            CredentialSlot::Tab(AuthField::ApiKeyValue) => "value",
            CredentialSlot::Tab(AuthField::BasicUsername) => "username",
            CredentialSlot::Tab(AuthField::ApiKeyName) => "key",
            CredentialSlot::Form(id) => id.key(),
            CredentialSlot::OAuth2(id) => id.key(),
            CredentialSlot::OAuth1(id) => id.key(),
        }
    }
}

/// One menu entry: a name the request can resolve, its kind and where it comes from —
/// never its value (module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableChoice {
    pub name: String,
    pub secret: bool,
    /// "Development", "Global", "Collection" — [`scope_display_name`].
    pub source: String,
}

impl VariableChoice {
    /// The muted text at the entry's end: the mask and "Secret" for a secret, "Default"
    /// for anything else, then the source.
    pub fn hint(&self) -> String {
        if self.secret {
            format!("{} {SECRET_KIND} · {}", api_model::MASK, self.source)
        } else {
            format!("{DEFAULT_KIND} · {}", self.source)
        }
    }

    /// The hint of a secret with no value here: "no value" where the mask would be.
    pub fn no_value_hint(&self) -> String {
        format!("{NO_VALUE_LABEL} · {SECRET_KIND} · {}", self.source)
    }
}

/// Every name `scopes` binds, once each, by its winning binding (module docs), sorted by
/// name. A name bound only by disabled variables resolves nowhere and is left out.
pub(crate) fn variable_choices(
    scopes: &ScopeStack,
    environment_name: Option<&str>,
) -> Vec<VariableChoice> {
    let mut names: Vec<&str> = scopes
        .scopes()
        .iter()
        .flat_map(|scope| scope.variables.iter().map(|variable| variable.key.as_str()))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| {
            let binding = scopes.find(name)?;
            Some(VariableChoice {
                name: name.to_string(),
                secret: binding.variable.kind == api_model::VariableKind::Secret,
                source: scope_display_name(scope_kind_of(scopes, name), environment_name),
            })
        })
        .collect()
}

/// The tab's picker state: one focus handle per control (the menu hands focus back to it
/// when it closes) and the one open menu.
pub(crate) struct VariablePicker {
    focus: Vec<(CredentialSlot, FocusHandle)>,
    open: Option<(CredentialSlot, Entity<ContextMenu>, Subscription)>,
    /// A variable was just picked: the menu's dismissal hands focus to the field it
    /// filled rather than back to the control.
    picked: bool,
}

impl VariablePicker {
    pub(crate) fn new(cx: &mut Context<AuthTab>) -> Self {
        Self {
            focus: CredentialSlot::ALL
                .into_iter()
                .map(|slot| (slot, cx.focus_handle().tab_stop(true)))
                .collect(),
            open: None,
            picked: false,
        }
    }

    fn focus_of(&self, slot: CredentialSlot) -> Option<&FocusHandle> {
        self.focus
            .iter()
            .find(|(candidate, _)| *candidate == slot)
            .map(|(_, handle)| handle)
    }
}

/// The "New secret variable…" field waiting for its variable (module docs).
struct PendingBinding {
    ticket: u64,
    tab: WeakEntity<AuthTab>,
    slot: CredentialSlot,
}

/// The app-wide ticket counter and the one pending binding.
#[derive(Default)]
struct VariableBindings {
    next_ticket: u64,
    pending: Option<PendingBinding>,
}

impl Global for VariableBindings {}

/// Answer `variables::VariableCreated`: the field holding its ticket binds itself to the
/// saved name.
pub(crate) fn init(cx: &mut App) {
    cx.on_action(on_variable_created);
}

fn on_variable_created(created: &VariableCreated, cx: &mut App) {
    let Some(bindings) = cx.try_global::<VariableBindings>() else {
        return;
    };
    if bindings
        .pending
        .as_ref()
        .is_none_or(|pending| pending.ticket != created.ticket)
    {
        return;
    }
    let Some(pending) = cx.global_mut::<VariableBindings>().pending.take() else {
        return;
    };
    let name = created.name.clone();
    if pending
        .tab
        .update(cx, |tab, cx| {
            // The auth type changed while the editor was open: the field that asked is
            // no longer on screen, so nothing is written into a type the user left.
            if tab.shows_slot(pending.slot) {
                tab.use_variable(pending.slot, &name, cx);
            }
        })
        .is_err()
    {
        // Handled: the tab closed while the editor was open; the variable is saved and
        // there is no field left to bind.
    }
}

impl AuthTab {
    /// What the "Use variable" menu lists right now (module docs).
    pub fn variable_choices(&self) -> Vec<VariableChoice> {
        variable_choices(&self.scopes, self.environment_name.as_deref())
    }

    /// Whether `choice` is a secret with no value the send would use — no local value
    /// and no keychain entry — read the way the variable line reads it, and never
    /// touching a value.
    pub fn lacks_value(&self, choice: &VariableChoice) -> bool {
        choice.secret
            && !self
                .scopes
                .find(&choice.name)
                .is_some_and(|binding| binding.value.is_some())
            && !keychain_resolves(&choice.name, &self.scopes, &self.secret_sources)
    }

    /// The hint the menu shows for `choice`: the mask only for a secret that has a value,
    /// "no value" otherwise.
    pub fn choice_hint(&self, choice: &VariableChoice) -> String {
        if self.lacks_value(choice) {
            choice.no_value_hint()
        } else {
            choice.hint()
        }
    }

    /// Set `slot`'s field to `{{name}}`, through the field itself so the tab's own edit
    /// path updates the auth.
    pub(crate) fn use_variable(
        &mut self,
        slot: CredentialSlot,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let input = self.slot_input(slot);
        let reference = format!("{{{{{name}}}}}");
        input.update(cx, |input, cx| input.set_text(&reference, cx));
    }

    /// Whether the active auth type shows `slot`'s field.
    pub(crate) fn shows_slot(&self, slot: CredentialSlot) -> bool {
        let shown_by = match slot {
            CredentialSlot::Tab(AuthField::BasicPassword | AuthField::BasicUsername) => {
                AuthType::Basic
            }
            CredentialSlot::Tab(AuthField::BearerToken) => AuthType::Bearer,
            CredentialSlot::Tab(AuthField::ApiKeyName | AuthField::ApiKeyValue) => AuthType::ApiKey,
            CredentialSlot::Form(FormFieldId::DigestPassword) => AuthType::Digest,
            CredentialSlot::Form(FormFieldId::JwtSecret) => AuthType::JwtBearer,
            CredentialSlot::Form(_) => AuthType::AwsSigV4,
            CredentialSlot::OAuth2(_) => AuthType::OAuth2,
            CredentialSlot::OAuth1(_) => AuthType::OAuth1,
        };
        self.auth_type() == shown_by
    }

    /// The open menu, while one is open — what a test reads.
    #[cfg(test)]
    pub(crate) fn variable_menu(&self) -> Option<Entity<ContextMenu>> {
        self.variable_picker
            .open
            .as_ref()
            .map(|(_, menu, _)| menu.clone())
    }

    /// Open `slot`'s menu under its control.
    pub(crate) fn open_variable_picker(
        &mut self,
        slot: CredentialSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.variable_picker.open.is_some() {
            return;
        }
        let tab = cx.weak_entity();
        let choices: Vec<(VariableChoice, String, bool)> = self
            .variable_choices()
            .into_iter()
            .map(|choice| {
                let hint = self.choice_hint(&choice);
                let lacks_value = self.lacks_value(&choice);
                (choice, hint, lacks_value)
            })
            .collect();
        let connect_label = self.workspace_connect.picker_label();
        let new_secret_label = self
            .workspace_connect
            .new_secret_label()
            .unwrap_or_else(|| NEW_SECRET_VARIABLE_LABEL.to_string());
        let menu = cx.new(|cx| {
            let mut menu = ContextMenu::new(cx);
            if let Some(label) = connect_label {
                let tab = tab.clone();
                menu = menu
                    .entry(label, move |_event, window, cx| {
                        let reopen = tab.clone();
                        if tab
                            .update(cx, |tab, cx| {
                                // Reopened once connected, so the workspace's variables
                                // are what the user sees next.
                                tab.workspace_connect
                                    .connect_then(window, cx, move |window, cx| {
                                        if reopen
                                            .update(cx, |tab, cx| {
                                                // The menu that asked is still up — its
                                                // dismissal is queued behind this — so it
                                                // goes now, with the subscription that would
                                                // close its successor.
                                                tab.variable_picker.open = None;
                                                tab.open_variable_picker(slot, window, cx)
                                            })
                                            .is_err()
                                        {
                                            // The tab closed before the connection landed.
                                        }
                                    })
                            })
                            .is_err()
                        {
                            // The tab was dropped while the menu was open.
                        }
                    })
                    .separator();
            }
            for (choice, hint, lacks_value) in choices {
                let tab = tab.clone();
                let name = choice.name;
                menu = menu
                    .entry(name.clone(), move |_event, _window, cx| {
                        if tab
                            .update(cx, |tab, cx| {
                                tab.variable_picker.picked = true;
                                tab.use_variable(slot, &name, cx);
                            })
                            .is_err()
                        {
                            // The tab was dropped while the menu was open; there is no
                            // field left to fill.
                        }
                    })
                    .hint(hint);
                if lacks_value {
                    menu = menu.hint_color(Color::Warning);
                }
            }
            let tab = tab.clone();
            menu.separator()
                .entry(new_secret_label, move |_event, window, cx| {
                    let add = tab.clone();
                    if tab
                        .update(cx, |tab, cx| {
                            // An unconnected tab connects first (`workspace_connect`): a
                            // secret created for it unbound could never resolve in it.
                            let connected = tab.workspace_connect.connect_then(
                                window,
                                cx,
                                move |window, cx| {
                                    if add
                                        .update(cx, |tab, cx| {
                                            tab.add_secret_variable(slot, window, cx)
                                        })
                                        .is_err()
                                    {
                                        // The tab closed before the connection landed.
                                    }
                                },
                            );
                            if !connected {
                                tab.add_secret_variable(slot, window, cx);
                            }
                        })
                        .is_err()
                    {
                        // The tab was dropped while the menu was open.
                    }
                })
        });
        let subscription = cx.subscribe_in(
            &menu,
            window,
            move |tab: &mut AuthTab, _menu, event: &ContextMenuEvent, window, cx| {
                if *event != ContextMenuEvent::Dismissed {
                    return;
                }
                tab.variable_picker.open = None;
                // A pick puts the cursor in the field it filled; Escape or a click away
                // hands focus back to the control.
                if std::mem::take(&mut tab.variable_picker.picked) {
                    let handle = tab.slot_input(slot).read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                } else if let Some(handle) = tab.variable_picker.focus_of(slot) {
                    window.focus(handle, cx);
                }
                cx.notify();
            },
        );
        menu.update(cx, |menu, cx| menu.focus(window, cx));
        self.variable_picker.open = Some((slot, menu, subscription));
        cx.notify();
    }

    /// "New secret variable…": open the variables editor with a new Secret row, the
    /// cursor in its key field, and wait under a fresh ticket for its saved name (module
    /// docs).
    pub(crate) fn add_secret_variable(
        &mut self,
        slot: CredentialSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bindings = cx.default_global::<VariableBindings>();
        bindings.next_ticket += 1;
        let ticket = bindings.next_ticket;
        match build_open_variables_editor(Some(""), true, Some(ticket), cx) {
            Some(action) => {
                cx.global_mut::<VariableBindings>().pending = Some(PendingBinding {
                    ticket,
                    tab: cx.weak_entity(),
                    slot,
                });
                window.dispatch_action(action, cx);
            }
            None => crate::save::show_toast(
                window.window_handle(),
                NO_EDITOR_MESSAGE,
                Severity::Error,
                cx,
            ),
        }
    }
}

impl VariablePicker {
    /// The "Use variable" control inside `slot`'s field frame, with its menu floating
    /// under it while open. A method of the picker, not the tab: the forms render their
    /// rows while the tab is being rendered, with only this state in hand.
    pub(crate) fn render(&self, slot: CredentialSlot, cx: &mut Context<AuthTab>) -> AnyElement {
        let menu = self
            .open
            .as_ref()
            .filter(|(open, _, _)| *open == slot)
            .map(|(_, menu, _)| menu.clone());
        let open = menu.is_some();
        let key = slot.key();
        let mut button = IconButton::new(
            ElementId::Name(SharedString::from(format!("auth-use-variable-{key}"))),
            IconName::Braces,
            Tooltip::text(USE_VARIABLE_LABEL).hidden(open),
        )
        .size(ButtonSize::Default)
        .on_click(
            cx.listener(move |tab, _event, window, cx| tab.open_variable_picker(slot, window, cx)),
        );
        if let Some(handle) = self.focus_of(slot) {
            button = button.focus_handle(handle.clone());
        }
        h_flex()
            .relative()
            .debug_selector(move || format!("auth-use-variable-{key}"))
            .child(button)
            .children(floating_menu_at_end(
                &menu,
                px_to_rems(CONTROL_HEIGHT_PX),
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "variable_picker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "variable_picker_no_value_tests.rs"]
mod no_value_tests;
