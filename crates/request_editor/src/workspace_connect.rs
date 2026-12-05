//! "Connect" for a tab the scope wire left unbound. A tab saved by a build
//! by an older build carries no workspace key, so after a restart the wire leaves it bound to
//! nothing — no scopes, no keychain (`pustman::scope_wiring`'s module docs) — and its
//! `{{variables}}` read "not defined in any scope" even while the very workspace that
//! defines them is open. "Set it…" and "New secret variable…" then created variables the
//! tab could never resolve.
//!
//! The wire now tells such a tab what the open workspace is and whether it may be
//! connected ([`WorkspaceConnect`]). The tab shows an inline notice under its URL row
//! naming the workspace, with one "Connect to <workspace>" action; its variable line says
//! an undefined name is unavailable because the tab isn't connected; and its Auth tab's
//! "Use variable" menu starts with the same Connect. On such a tab "Set it…" and "New
//! secret variable…" read "Connect to <workspace> and set it…" and "Connect to
//! <workspace> and add a secret variable…": they connect it first, then do what they
//! always did, so the variable they define resolves in that tab.
//!
//! Every Connect goes through one confirm dialog (`connect_confirm`) that names the
//! workspace, the host the tab sends to and any setting on its draft that weakens the
//! send — read off the draft at the moment of the click ([`DescribeHandler`]). The
//! user's Connect there is the consent; Cancel binds nothing. A Connect whose workspace
//! has meanwhile changed binds nothing and says so ([`NOTHING_CONNECTED_MESSAGE`]).
//!
//! `Decision:` connecting is the wire's own binding (`pustman::scope_wiring::connect`),
//! handed to the tab as a [`ConnectHandler`] closure: this crate cannot depend on the
//! app crate, and the closure names the one workspace the notice names, so a click that
//! lands after another folder opened binds to nothing. It runs deferred: binding pushes
//! scopes into this very editor and its Auth tab, which a click handler is in the middle
//! of updating.
//!
//! `Decision:` a tab the wire must keep unbound — one bound to another folder, or one
//! restored from a draft saved while kept unbound — gets the notice with the reason and
//! no action ([`WorkspaceConnect::Unavailable`]). The reason sticks to the tab
//! ([`KeptUnbound`]) and is saved with its draft (`restore_binding`), so a restart never
//! turns it into a connectable tab nor asks again on every launch.
//!
//! A tab opened from History binds at once when its row was recorded in the open folder.
//! Recorded in another folder, or in none the row knows, it is offered a Connect that
//! names its History reason ([`WorkspaceConnect::Offer`]'s `reason`), and History asks
//! the confirm right away (`history_panel::open_entry`): the confirm is the consent, so
//! Cancel leaves the notice and its Connect for a change of mind.

use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Context, Window};
use ui::prelude::*;

use crate::RequestEditor;
use crate::auth_tab::AuthTab;

/// Test hook: the notice under the URL row.
pub const WORKSPACE_CONNECT_NOTICE_SELECTOR: &str = "workspace-connect-notice";

/// What the toast says when a confirmed Connect bound nothing.
pub const NOTHING_CONNECTED_MESSAGE: &str = "The workspace changed — nothing was connected";

/// The longest workspace name or host shown before it is cut.
const MAX_SHOWN_CHARS: usize = 80;

/// The wire's binding for one tab, run when the user connects it; whether it bound.
pub type ConnectHandler = Rc<dyn Fn(&mut App) -> bool>;

/// What a connection grants, read off the tab's draft when the user asks to connect.
pub type DescribeHandler = Rc<dyn Fn(&App) -> ConnectGrant>;

/// Why the wire keeps a tab unbound from the open workspace (module docs); it sticks to
/// the tab and is saved with its draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptUnbound {
    /// Opened from History: its draft came from wherever the row was recorded.
    History,
    /// Bound to, or saved bound to, another workspace folder.
    OtherFolder,
}

impl KeptUnbound {
    /// How the marker is saved in a draft.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            KeptUnbound::History => "history",
            KeptUnbound::OtherFolder => "other_folder",
        }
    }

    /// The marker a saved draft names; `None` for anything else.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "history" => Some(KeptUnbound::History),
            "other_folder" => Some(KeptUnbound::OtherFolder),
            _ => None,
        }
    }

    /// The notice's reason, naming the open workspace.
    pub fn reason(self, workspace: &str) -> String {
        match self {
            KeptUnbound::History => format!(
                "This tab was opened from History recorded in another workspace folder, so it can't use {workspace}'s variables or secrets."
            ),
            KeptUnbound::OtherFolder => format!(
                "This tab belongs to another workspace folder, so it can't use {workspace}'s variables or secrets."
            ),
        }
    }
}

/// What connecting a tab hands it, as the confirm dialog says it: where its requests go
/// and which of its settings weaken them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectGrant {
    /// Where the tab sends, in words: "api.example.test", or what decides it.
    pub destination: String,
    /// One sentence per risky setting on the draft.
    pub warnings: Vec<String>,
}

impl ConnectGrant {
    /// The grant of a draft sending to `url` with `settings`: the settings the wire's
    /// binding rule guards (TLS verification, Authorization across redirects) and the
    /// other per-request ones that weaken a send.
    pub fn of(url: &str, settings: Option<&api_model::RequestSettings>) -> Self {
        let mut warnings = Vec::new();
        if let Some(settings) = settings {
            if settings.verify_tls == Some(false) {
                warnings.push(String::from(
                    "TLS certificate verification is off for this request.",
                ));
            }
            if settings.keep_authorization == Some(true) {
                warnings.push(String::from(
                    "The Authorization header is kept across redirects, which can carry it to another host.",
                ));
            }
            if settings.proxy_bypass == Some(true) {
                warnings.push(String::from("This request bypasses the configured proxy."));
            }
        }
        Self {
            destination: destination_of(url),
            warnings,
        }
    }
}

/// Where a URL template sends, in words (the confirm dialog's host): its host, the
/// variable that decides it, or that it has none yet. A URL without `{{variables}}` is
/// read by the same WHATWG parser the send uses (`url::Url`), so the dialog can never
/// name a host other than the one the request goes to (`\` is a path separator for
/// http(s); a hand split would read `https://a.example\@b.example/` as `b.example`).
/// A template is not a URL a parser accepts yet, so its authority is read as text.
fn destination_of(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return String::from("whatever host you enter (the URL has no host yet)");
    }
    if !url.contains("{{") {
        return match url::Url::parse(url) {
            Ok(parsed) => match (parsed.host_str(), parsed.port()) {
                (Some(host), Some(port)) => plain_text(&format!("{host}:{port}")),
                (Some(host), None) => plain_text(host),
                (None, _) => String::from("no host (the URL has none)"),
            },
            Err(_) => String::from("no host yet (the URL is not valid)"),
        };
    }
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.is_empty() {
        String::from("whatever host you enter (the URL has no host yet)")
    } else if host.contains("{{") {
        format!("the host {} resolves to", plain_text(host))
    } else {
        format!("the host this URL resolves to ({})", plain_text(host))
    }
}

/// `text` from an untrusted file as one plain line: control characters (newlines and
/// bidirectional overrides included) become U+FFFD, and a long one is cut with "…".
pub fn plain_text(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .map(|character| {
            if character.is_control() || is_bidi_control(character) {
                char::REPLACEMENT_CHARACTER
            } else {
                character
            }
        })
        .take(MAX_SHOWN_CHARS)
        .collect();
    if text.chars().count() > MAX_SHOWN_CHARS {
        shown.push('…');
    }
    shown
}

/// The bidirectional formatting characters, which can make shown text read as other text.
fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// What the open workspace means for a tab the wire has not bound (module docs).
#[derive(Clone, Default)]
pub enum WorkspaceConnect {
    /// Nothing to say: the tab is bound to the open workspace, or no workspace is open.
    #[default]
    None,
    /// The tab may be connected to `workspace` by the user.
    Offer {
        workspace: String,
        connect: ConnectHandler,
        describe: DescribeHandler,
        /// Why the tab names a workspace of its own, when it does (a History tab): the
        /// notice says it instead of the plain "isn't connected".
        reason: Option<KeptUnbound>,
    },
    /// The tab must stay unbound from `workspace`, for `kind`.
    Unavailable {
        workspace: String,
        kind: KeptUnbound,
    },
}

impl PartialEq for WorkspaceConnect {
    /// Two states are equal when they show the same thing: a re-pushed offer with a new
    /// closure for the same workspace changes nothing on screen.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (
                Self::Offer {
                    workspace: left,
                    reason: left_reason,
                    ..
                },
                Self::Offer {
                    workspace: right,
                    reason: right_reason,
                    ..
                },
            ) => left == right && left_reason == right_reason,
            (
                Self::Unavailable {
                    workspace: left,
                    kind: left_kind,
                },
                Self::Unavailable {
                    workspace: right,
                    kind: right_kind,
                },
            ) => left == right && left_kind == right_kind,
            _ => false,
        }
    }
}

impl std::fmt::Debug for WorkspaceConnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => formatter.write_str("None"),
            Self::Offer {
                workspace, reason, ..
            } => formatter
                .debug_struct("Offer")
                .field("workspace", workspace)
                .field("reason", reason)
                .finish_non_exhaustive(),
            Self::Unavailable { workspace, kind } => formatter
                .debug_struct("Unavailable")
                .field("workspace", workspace)
                .field("kind", kind)
                .finish(),
        }
    }
}

impl WorkspaceConnect {
    /// The notice's message; `None` when there is no notice.
    pub fn notice(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Offer {
                workspace,
                reason: Some(kind),
                ..
            } => Some(kind.reason(workspace)),
            Self::Offer { workspace, .. } => Some(format!(
                "This tab isn't connected to {workspace}, so it can't use its variables or secrets."
            )),
            Self::Unavailable { workspace, kind } => Some(kind.reason(workspace)),
        }
    }

    /// Why the tab is kept unbound, when it is.
    pub fn kept_unbound(&self) -> Option<KeptUnbound> {
        match self {
            Self::Unavailable { kind, .. } => Some(*kind),
            Self::None | Self::Offer { .. } => None,
        }
    }

    /// The notice's action label; `None` when the tab may not be connected.
    pub fn action_label(&self) -> Option<String> {
        match self {
            Self::Offer { workspace, .. } => Some(format!("Connect to {workspace}")),
            Self::None | Self::Unavailable { .. } => None,
        }
    }

    /// The "Use variable" menu's first entry; `None` when the tab may not be connected.
    pub fn picker_label(&self) -> Option<String> {
        match self {
            Self::Offer { workspace, .. } => {
                Some(format!("Connect to {workspace} to use its variables"))
            }
            Self::None | Self::Unavailable { .. } => None,
        }
    }

    /// "Set it…" on a tab that may be connected; `None` when it is "Set it…" as ever.
    pub fn set_it_label(&self) -> Option<String> {
        match self {
            Self::Offer { workspace, .. } => Some(format!("Connect to {workspace} and set it…")),
            Self::None | Self::Unavailable { .. } => None,
        }
    }

    /// "New secret variable…" on a tab that may be connected; `None` when it is the
    /// plain entry.
    pub fn new_secret_label(&self) -> Option<String> {
        match self {
            Self::Offer { workspace, .. } => {
                Some(format!("Connect to {workspace} and add a secret variable…"))
            }
            Self::None | Self::Unavailable { .. } => None,
        }
    }

    /// What the variable line says of a name nothing resolves, when the reason is that
    /// the tab is not connected; `None` when it is (or no workspace is open).
    pub fn unresolved_message(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Offer { workspace, .. } | Self::Unavailable { workspace, .. } => Some(format!(
                "can't be resolved: this tab isn't connected to {workspace}."
            )),
        }
    }

    /// Whether the user may connect the tab.
    pub fn is_offer(&self) -> bool {
        matches!(self, Self::Offer { .. })
    }

    /// Ask the user to confirm the connection (`connect_confirm`), then connect the tab
    /// and run `then` — all after the current update (module docs). `then` runs only
    /// when the tab bound; a Connect that bound nothing is told as a toast. Whether
    /// there was a connection to offer: `false` leaves `then` unrun.
    pub fn connect_then(
        &self,
        window: &Window,
        cx: &mut App,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> bool {
        let Self::Offer {
            workspace,
            connect,
            describe,
            ..
        } = self
        else {
            return false;
        };
        let workspace = workspace.clone();
        let connect = Rc::clone(connect);
        let describe = Rc::clone(describe);
        // Deferred: the draft is read off the editor a click handler is updating now.
        window.defer(cx, move |window, cx| {
            let request = crate::connect_confirm::ConnectRequest {
                workspace,
                grant: describe(cx),
                connect,
                then: Box::new(then),
            };
            crate::connect_confirm::open(request, window, cx)
        });
        true
    }
}

/// The notice under a tab's URL row (module docs): the message and, when the tab may be
/// connected, its one action. `None` when there is nothing to say. One notice for every
/// editor kind; each passes its own handler.
pub(crate) fn render_notice(
    connect: &WorkspaceConnect,
    on_connect: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let message = connect.notice()?;
    let banner = Banner::new(
        SharedString::new_static(WORKSPACE_CONNECT_NOTICE_SELECTOR),
        SharedString::from(message),
    )
    .severity(Severity::Warning);
    let banner = match connect.action_label() {
        Some(label) => banner.action(SharedString::from(label), on_connect),
        None => banner,
    };
    Some(
        div()
            .debug_selector(|| WORKSPACE_CONNECT_NOTICE_SELECTOR.to_string())
            .min_w_0()
            .child(banner)
            .into_any_element(),
    )
}

impl RequestEditor {
    /// Why the wire keeps this tab unbound, when it does (module docs).
    pub fn kept_unbound(&self) -> Option<KeptUnbound> {
        self.kept_unbound
    }

    /// What the open workspace means for this tab — what a test reads.
    pub fn workspace_connect(&self) -> &WorkspaceConnect {
        &self.workspace_connect
    }

    /// The scope wire's word on this tab (module docs); its Auth tab's picker and the
    /// variable line follow it.
    pub fn set_workspace_connect(&mut self, connect: WorkspaceConnect, cx: &mut Context<Self>) {
        let changed = self.workspace_connect != connect;
        // The reason sticks, and is saved with the draft (module docs).
        if self.kept_unbound.is_none() {
            self.kept_unbound = connect.kept_unbound();
        }
        // Stored even when it shows the same: the newest handler names the newest open.
        self.workspace_connect = connect.clone();
        self.auth_tab
            .update(cx, |tab, cx| tab.set_workspace_connect(connect, cx));
        if changed {
            self.refresh_variable_line(cx);
            cx.notify();
        }
    }

    /// The notice's Connect.
    pub fn connect_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_connect
            .connect_then(window, cx, |_window, _cx| {});
    }

    pub(crate) fn render_workspace_connect(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        render_notice(
            &self.workspace_connect,
            cx.listener(|editor, _event, window, cx| editor.connect_workspace(window, cx)),
        )
    }
}

impl AuthTab {
    /// The scope wire's word on this tab's editor: the "Use variable" menu offers its
    /// Connect first (module docs).
    pub fn set_workspace_connect(&mut self, connect: WorkspaceConnect, cx: &mut Context<Self>) {
        if self.workspace_connect != connect {
            cx.notify();
        }
        self.workspace_connect = connect;
    }
}

#[cfg(test)]
#[path = "workspace_connect_tests.rs"]
mod tests;
