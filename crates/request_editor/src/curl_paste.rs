//! cURL paste and Copy as cURL (PRD REQ-HTTP-13).
//!
//! Pasting a cURL command into the URL bar imports the request it describes, as one
//! undoable change; `request::CopyAsCurl` writes the draft back out as a cURL command.
//! The conversion itself is `api_model::curl`'s ([`parse_curl`], [`to_curl`]) — this
//! module is only the editor's side of it.
//!
//! `Decision:` the `text_input::Paste` capture sits on the element that wraps the URL
//! bar in [`crate::RequestEditor::render`], not on the editor root with a focus check:
//! the dispatch path reaches that wrapper exactly while focus is inside the URL bar and
//! never while a Params or Headers cell has focus (where a paste must stay a plain
//! paste) — the same scope in element form. `UrlBar`'s URL field and its focus handle
//! are private to `url_bar`, which this module does not touch, so no exact focus
//! check is reachable from here. The one field the wrapper also covers is the URL bar's
//! transient custom-method field: pasting a cURL command while a method token is being
//! typed imports too, which is what "paste a cURL command in the URL bar" means there
//! (a cURL command is not a method token and would be rejected).
//!
//! `Decision:` the undo is an inline "Undo import" row under the URL bar — a [`Button`],
//! so it is a tab stop Enter and Space activate — instead of a keystroke:
//! `text_input::Undo` (Ctrl/Cmd-Z) would have to be captured across the whole editor to
//! be reachable right after a paste, which would swallow the undo of a table-cell edit,
//! and a dedicated action would need one this module avoids adding.

use api_model::{HttpRequest, parse_curl, to_curl};
use gpui::{App, ClipboardItem, Context, Focusable, Window};
use pustman_actions::request;
use text_input::input::Paste;
use ui::prelude::*;

use crate::RequestEditor;
use crate::send::InlineError;

/// Test hook: the row under the URL bar that says a cURL command was imported and
/// offers to undo it.
pub const UNDO_IMPORT_SELECTOR: &str = "undo-curl-import";

/// `text` as a cURL command, when it is one: what a paste over the URL bar imports.
pub(crate) fn curl_command(text: &str) -> Option<&str> {
    let command = text.trim_start();
    command.starts_with("curl ").then_some(command)
}

impl RequestEditor {
    /// The [`Paste`] captured over the URL bar: a clipboard holding a cURL command is
    /// imported as the request it describes instead of being typed into the field.
    /// Anything else — and any paste elsewhere in the editor — keeps bubbling to the
    /// focused field's own paste.
    pub(super) fn handle_paste_curl(
        &mut self,
        _: &Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The URL row also holds the custom method field, where a command is only text.
        let url_focused = self
            .url_bar
            .read(cx)
            .url_input()
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx);
        if !url_focused {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let Some(command) = curl_command(&text) else {
            return;
        };
        // The command is this editor's now: it never lands in the URL field, not even
        // when it fails to parse (the field keeps what it had).
        cx.stop_propagation();
        self.import_curl(command, window, cx);
    }

    /// `request::CopyAsCurl`: the draft as a cURL command on the clipboard.
    /// The command is never logged — it carries the request's headers and body verbatim.
    pub(super) fn handle_copy_as_curl(
        &mut self,
        _: &request::CopyAsCurl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_as_curl(window, cx);
    }

    /// The draft as a cURL command on the clipboard — the one path behind
    /// `request::CopyAsCurl`, the breadcrumb's button and the Send menu — confirmed with
    /// a toast where the window hosts the workspace shell (a bare window has no toasts).
    pub fn copy_as_curl(&self, window: &mut Window, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(to_curl(&self.draft)));
        if window.root::<workspace::Workspace>().flatten().is_some() {
            crate::save::show_toast(
                window.window_handle(),
                crate::breadcrumb::COPIED_AS_CURL_MESSAGE,
                Severity::Success,
                cx,
            );
        }
    }

    /// The undo banner under the URL bar, while a cURL import can be taken back: a
    /// compact [`Banner`] — the fact in the Info severity's tint, and one small
    /// secondary action at the same type size as its message, instead of a tiny muted
    /// label beside a large outlined button.
    pub(super) fn render_import_undo(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // No import to undo renders no row at all.
        self.pre_import_request.as_ref()?;
        Some(
            div()
                .debug_selector(|| UNDO_IMPORT_SELECTOR.to_string())
                .child(
                    Banner::new(
                        ElementId::Name(SharedString::new_static("undo-curl-import")),
                        SharedString::new_static("Imported a cURL command"),
                    )
                    .severity(Severity::Info)
                    .action(
                        SharedString::new_static("Undo import"),
                        cx.listener(|this, _event, window, cx| this.undo_import(window, cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    /// Import `command` as this tab's request, keeping the request it replaces for one
    /// undo. A command that does not parse changes nothing and says why under the URL
    /// bar, where the paste happened (AGENTS.md — errors reach the user).
    fn import_curl(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let request = match parse_curl(command) {
            Ok(request) => request,
            Err(error) => {
                self.inline_error = Some(InlineError {
                    message: format!("Could not import the cURL command: {error}"),
                    fix: String::from(
                        "Paste a whole cURL command — the text a browser's Network tab or a shell copies.",
                    ),
                });
                cx.notify();
                return;
            }
        };
        self.pre_import_request = Some(self.draft.clone());
        self.replace_request(request, window, cx);
    }

    /// Take the last import back in one step: the request it replaced is again the
    /// draft, the URL bar and both tables — and the tab's dirty dot is again whatever
    /// that request was before the import.
    fn undo_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(previous) = self.pre_import_request.take() else {
            return;
        };
        self.replace_request(previous, window, cx);
    }

    /// Make `request` this tab's request everywhere it shows: the draft, and the URL
    /// bar, Params, Headers, Body and Auth rebuilt from it — the same construction
    /// [`crate::RequestEditor::new`] uses, because an import replaces the whole request
    /// rather than mapping it field by field. A tab left holding the replaced
    /// request's state would overwrite the imported body or auth on its next edit
    /// (the review finding this rebuild closes).
    fn replace_request(
        &mut self,
        request: HttpRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft = request.clone();
        // The Auth tab keeps its parent chain: an import replaces the request in
        // place, so the folder and collection above it are unchanged.
        let parents = self.auth_tab.read(cx).parents().to_vec();
        // The one construction path `RequestEditor::new` builds from,
        // installed over the fields of the request being replaced.
        let fields = Self::build_request_fields(&request, window, cx);
        fields
            .auth_tab
            .update(cx, |tab, cx| tab.set_parents(parents, cx));
        fields.install(self, cx);
        // The rebuilt fields hold empty scopes until the editor's own are pushed into
        // them again — `{{variables}}` must keep resolving against one set everywhere
        //.
        self.refresh_highlights(cx);
        // The old request's errors, the TLS offer's included, do not describe this one.
        self.clear_stale_error();
        cx.notify();
        // The paste happened in the URL field; the rebuilt bar is a new field to type
        // in, so the cursor goes where the user left it.
        self.focus_url_bar(window, cx);
    }
}

#[cfg(test)]
#[path = "curl_paste_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "curl_paste_banner_tests.rs"]
mod banner_tests;

#[cfg(test)]
#[path = "replace_request_fields_tests.rs"]
mod replace_request_fields_tests;

#[cfg(test)]
#[path = "curl_paste_tls_offer_tests.rs"]
mod tls_offer_tests;

#[cfg(test)]
#[path = "curl_paste_custom_method_tests.rs"]
mod custom_method_tests;
