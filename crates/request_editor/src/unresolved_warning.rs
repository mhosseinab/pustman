//! The pre-send unresolved-variable warning (PRD REQ-VAR-07): when a send would go out
//! with `{{names}}` nothing resolves, the send is held back and a non-blocking bar above
//! the URL bar lists the names, offers "Set <name>" for each name it spells out, offers
//! "Send anyway" and can be dismissed. While it shows it re-checks on every draft edit,
//! scope change and keychain change (`recheck_unresolved`), so it always names what the
//! request has *now* — a fixed variable or a secret just set takes it down. The warning
//! also travels with the send's outcome into the Console (`send`'s `record_outcome` via
//! `console::feed`): one write, never a second one beside it.
//!
//! `Decision:` one problem is said in one place per state of a send. Before a send,
//! the variable line names an unresolved variable and offers "Set it…"; an edit never
//! raises the bar. A held-back send raises the bar, the one notice that offers both the
//! fix and "Send anyway"; the line then keeps only the name's chip. A send that failed
//! on an unresolved secret ("Send anyway" on one) is the response's error panel, with
//! its "Set <name>" buttons: the URL row's inline error and the line leave it to the
//! panel, and the next held-back send's bar replaces that panel
//! (`send::supersede_secret_failure`).
//!
//! `Decision:` the bar's names come from `resolve_request` against the editor's own
//! scopes (`RequestEditor`'s `scopes`) — the very stack the send resolves with —
//! minus the secret names the editor's [`SecretSources`](crate::variable_hover::SecretSources)
//! would resolve at send:
//! `http_engine::prepare` fetches those from the keychain before it resolves, so
//! listing them would hold back a send that would resolve them. The rule is the one
//! `prepare` reads by — a secret-kind variable with no local value and a keychain key
//! — and a secret with no key stays on the bar, where `prepare` fails the send as an
//! unresolved secret. Nothing outside tests calls
//! `RequestEditor::set_scopes` until the environment wire, so that stack is
//! empty in practice and every name is unresolved — the truth today. Cmd/Ctrl-Enter
//! while the bar shows re-checks and shows the bar again; only the bar's own "Send anyway"
//! sends with unresolved names.

use api_model::VariableKind;
use gpui::{AnyElement, Context, Entity, Window};
use http_engine::Warning;
use response_viewer::ResponseView;
use ui::prelude::*;

use variables::ScopeStack;

use crate::RequestEditor;
use crate::variable_hover::{SecretSources, scope_kind_of};
use crate::variable_line::{VariableFix, VariableLineHost, fix_tooltip};

/// Test hook: the warning bar above the URL bar while a send would use unresolved
/// variables.
pub const UNRESOLVED_WARNING_SELECTOR: &str = "unresolved-warning";

/// Test hook: the bar's "Send anyway" button.
pub const SEND_ANYWAY_SELECTOR: &str = "send-anyway";

/// Test hook: the bar's dismiss button.
pub const DISMISS_WARNING_SELECTOR: &str = "dismiss-unresolved-warning";

/// How many names the bar spells out before it counts the rest.
const NAMES_SHOWN: usize = 3;

/// The names a send would use without a value (REQ-VAR-07), in first-appearance order
/// across the request. Names only — a warning never carries values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedWarning {
    names: Vec<String>,
}

impl UnresolvedWarning {
    pub(super) fn new(names: Vec<String>) -> Self {
        Self { names }
    }

    /// Every name, in the order the request first uses them.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The bar's line: the first few names spelled out, then how many more it holds
    /// back (the full list is the tooltip).
    pub fn summary(&self) -> String {
        let shown: Vec<&str> = self
            .names
            .iter()
            .take(NAMES_SHOWN)
            .map(String::as_str)
            .collect();
        if self.names.len() <= NAMES_SHOWN {
            shown.join(", ")
        } else {
            format!(
                "{} and {} more",
                shown.join(", "),
                self.names.len() - NAMES_SHOWN
            )
        }
    }

    /// Every name spelled out — the tooltip over the bar's truncated line.
    pub fn full_list(&self) -> String {
        self.names.join(", ")
    }

    /// The names the bar spells out, each with its own "Set <name>" when the variable
    /// line knows the fix: the line leaves these to the bar.
    pub(crate) fn offered_names(&self) -> &[String] {
        self.names.get(..NAMES_SHOWN).unwrap_or(&self.names)
    }
}

/// The unresolved names a notice other than the variable line already shows with their
/// fix ([`VariableLineHost::noticed_names`]): the ones the bar spells out while it
/// shows, and the secrets the response's error panel offers "Set <name>" for after a
/// send failed on them.
pub(crate) fn noticed_names(
    warning: Option<&UnresolvedWarning>,
    response_view: &Entity<ResponseView>,
    cx: &App,
) -> Vec<String> {
    let mut names: Vec<String> = warning
        .map(|warning| warning.offered_names().to_vec())
        .unwrap_or_default();
    if let Some(secrets) = response_view.read(cx).unresolved_secret_names() {
        names.extend(secrets.iter().cloned());
    }
    names
}

/// What the bar's fix button for `name` says.
pub(crate) fn set_from_bar_label(name: &str) -> String {
    format!("Set {name}")
}

/// The names the pre-send check reported unresolved, when that is what it reported.
pub(super) fn unresolved_names(warnings: &[Warning]) -> Option<&[String]> {
    warnings.iter().find_map(|warning| match warning {
        Warning::UnresolvedVariables(names) => Some(names.as_slice()),
        Warning::TlsVerifyDisabled
        | Warning::AuthIncomplete { .. }
        | Warning::AuthUnsupported { .. } => None,
    })
}

/// The pre-send check's [`Warning`]s as the bar and the send's Console entry see them
/// (REQ-VAR-07): the names [`keychain_resolves`] are dropped — the send resolves them,
/// so they are not unresolved — and a [`Warning::UnresolvedVariables`] the drop
/// empties goes with them, so nothing warns about a send that had nothing to warn
/// about. Shared by every editor that sends through the pipeline (HTTP, GraphQL).
pub(crate) fn drop_keychain_resolved(
    warnings: Vec<Warning>,
    scopes: &ScopeStack,
    sources: &SecretSources,
) -> Vec<Warning> {
    warnings
        .into_iter()
        .filter_map(|warning| match warning {
            Warning::UnresolvedVariables(names) => {
                let names: Vec<String> = names
                    .into_iter()
                    .filter(|name| !keychain_resolves(name, scopes, sources))
                    .collect();
                (!names.is_empty()).then_some(Warning::UnresolvedVariables(names))
            }
            other => Some(other),
        })
        .collect()
}

/// Whether the send's keychain resolves `name` although `scopes` cannot: the
/// winning variable is a secret with no local value and `sources` names its keychain
/// entry. `http_engine::prepare` reads exactly these before it resolves, so they are
/// resolved at send. Only the key is asked here, never the value: every keychain read
/// can prompt the user (macOS). A key with nothing stored still passes — `prepare` then
/// fails the send as an unresolved secret, which reaches the user.
pub(crate) fn keychain_resolves(name: &str, scopes: &ScopeStack, sources: &SecretSources) -> bool {
    let Some(binding) = scopes.find(name) else {
        return false;
    };
    binding.value.is_none()
        && binding.variable.kind == VariableKind::Secret
        && scope_kind_of(scopes, name).is_some_and(|kind| (sources.key_of)(kind, name).is_some())
}

impl RequestEditor {
    /// [`drop_keychain_resolved`] against this editor's scopes and keychain.
    pub(super) fn drop_keychain_resolved(&self, warnings: Vec<Warning>) -> Vec<Warning> {
        drop_keychain_resolved(warnings, &self.scopes, &self.secret_sources)
    }

    /// The warning bar's state — [`Some`] while a send would use unresolved variables
    /// (REQ-VAR-07).
    pub fn unresolved_warning(&self) -> Option<&UnresolvedWarning> {
        self.unresolved_warning.as_ref()
    }

    /// Re-run the pre-send check on a showing bar against the draft as it is now
    /// (REQ-VAR-07): an edit, a scope change or a keychain change re-checks, so the bar
    /// lists the names the request has after the change — or disappears once the change
    /// resolved them. Only a send raises the bar: before one, the variable line is the
    /// one notice that names an unresolved variable and offers its fix (module docs).
    /// The check resolves against the editor's scopes — the same stack the send uses —
    /// and knows the keychain the send reads ([`Self::drop_keychain_resolved`]). A draft
    /// that does not resolve at all (an unparseable URL mid-edit, a variable cycle) has
    /// no warning to show: the send itself reports that failure when the user tries it.
    pub(super) fn recheck_unresolved(&mut self, cx: &mut Context<Self>) {
        // Every draft edit lands here, so the tab strip's badges follow it too.
        self.refresh_tab_badges(cx);
        self.refresh_variable_line(cx);
        if self.unresolved_warning.is_none() {
            return;
        }
        let ancestors = self.auth_ancestors(cx);
        let checked = match self.presend_check(&ancestors) {
            Ok(warnings) => {
                unresolved_names(&warnings).map(|names| UnresolvedWarning::new(names.to_vec()))
            }
            // A request that cannot resolve has no names to warn about; `begin_send`
            // turns the failure into the inline error it deserves.
            Err(_) => None,
        };
        if checked != self.unresolved_warning {
            self.unresolved_warning = checked;
            cx.notify();
        }
    }

    /// Dismiss the bar without sending. A dismiss never sticks past the next check: the
    /// bar comes back if the names are still unresolved when the user edits or sends.
    pub(super) fn dismiss_unresolved_warning(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unresolved_warning = None;
        cx.notify();
        // The button this click landed on is gone with the bar; a keyboard user's focus
        // must not disappear with it.
        window.focus(&self.focus_handle, cx);
    }

    /// The bar above the URL bar (REQ-VAR-07): the names a send would use without a
    /// value, truncated with the full list in a tooltip, then the two ways past it.
    /// Non-blocking: nothing else in the editor is disabled while it shows.
    pub(super) fn render_unresolved_warning(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let warning = self.unresolved_warning.as_ref()?;
        Some(unresolved_bar(
            self,
            warning,
            cx.listener(|this, _event, window, cx| this.send_anyway(window, cx)),
            cx.listener(|this, _event, window, cx| this.dismiss_unresolved_warning(window, cx)),
            cx,
        ))
    }
}

/// The bar itself (REQ-VAR-07) — the one notice a held-back send raises: the names a
/// send would use without a value, truncated with the full list in a tooltip, a
/// "Set <name>" for each name it spells out that the variable line knows the fix for,
/// then "Send anyway" and dismiss. Non-blocking: nothing else in the editor is disabled
/// while it shows. One bar for every editor that sends (HTTP, GraphQL); each passes
/// itself, for the fixes, and its own two handlers.
///
/// A fix button carries the line's own `variable-fix-<name>` debug key: while the bar
/// shows, the line leaves that name's fix to it ([`VariableLineHost::noticed_names`]),
/// so exactly one control on screen fixes each name.
pub(crate) fn unresolved_bar<T: VariableLineHost>(
    host: &T,
    warning: &UnresolvedWarning,
    send_anyway: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &mut Context<T>,
) -> AnyElement {
    let full_list = SharedString::from(warning.full_list());
    let fixes: Vec<(String, VariableFix)> = warning
        .offered_names()
        .iter()
        .filter_map(|name| Some((name.clone(), host.line().fix_for(name)?)))
        .collect();
    let fix_buttons: Vec<AnyElement> = fixes
        .into_iter()
        .map(|(name, fix)| {
            let key = format!("variable-fix-{name}");
            let tooltip = fix_tooltip(&fix);
            div()
                .debug_selector({
                    let key = key.clone();
                    move || key
                })
                .child(
                    Button::new(SharedString::from(key), set_from_bar_label(&name))
                        .size(ButtonSize::Medium)
                        .style(ButtonStyle::Tinted(TintColor::Warning))
                        .tooltip(Tooltip::text(tooltip))
                        .on_click(cx.listener(move |host, _event, window, cx| {
                            host.apply_line_fix(&name, &fix, window, cx)
                        })),
                )
                .into_any_element()
        })
        .collect();
    h_flex()
        .id(ElementId::Name(SharedString::new_static(
            UNRESOLVED_WARNING_SELECTOR,
        )))
        .debug_selector(|| UNRESOLVED_WARNING_SELECTOR.to_string())
        .items_center()
        .flex_wrap()
        .gap(DynamicSpacing::Base03.rems(cx))
        .px(DynamicSpacing::Base03.rems(cx))
        .py(DynamicSpacing::Base02.rems(cx))
        .rounded_md()
        .border_1()
        .border_color(Severity::Warning.border(cx))
        .bg(Severity::Warning.background(cx))
        .child(
            h_flex()
                .id(SharedString::new_static("unresolved-warning-names"))
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(DynamicSpacing::Base03.rems(cx))
                .tooltip(Tooltip::text(full_list).builder())
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    Label::new(SharedString::from(format!(
                        "Unresolved variables: {}",
                        warning.summary()
                    )))
                    .size(LabelSize::Small)
                    .color(Color::Warning)
                    .truncate(),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(DynamicSpacing::Base03.rems(cx))
                .children(fix_buttons)
                .child(
                    div()
                        .debug_selector(|| SEND_ANYWAY_SELECTOR.to_string())
                        .child(
                            Button::new("send-anyway", SharedString::new_static("Send anyway"))
                                .size(ButtonSize::Medium)
                                .style(ButtonStyle::Outlined)
                                .tooltip(Tooltip::text(SharedString::new_static(
                                    "Send the request with these names left as they are",
                                )))
                                .on_click(send_anyway),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| DISMISS_WARNING_SELECTOR.to_string())
                        .child(
                            IconButton::new(
                                "dismiss-unresolved-warning",
                                IconName::X,
                                Tooltip::text(SharedString::new_static("Dismiss this warning")),
                            )
                            .on_click(dismiss),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "unresolved_warning_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "unresolved_warning_keychain_tests.rs"]
mod keychain_tests;

#[cfg(test)]
#[path = "unresolved_notice_tests.rs"]
mod notice_tests;
