//! The URL bar's own entries in its field's right-click menu, after the standard
//! editing ones (`text_input::field_menu`): Paste as cURL and Copy as cURL where the
//! bar sits in an HTTP request editor, then Copy resolved URL, Encode and Decode
//! selection, and Clear URL.
//!
//! `Decision:` every entry reuses a path that already exists. Paste as cURL dispatches
//! the field's `Paste`, which the request editor's capture (`curl_paste`) turns into an
//! import; Copy as cURL dispatches `request::CopyAsCurl`; Clear URL is Select All then
//! Backspace, so it undoes like typing. The cURL entries only appear where those
//! handlers are on the field's dispatch path — the WebSocket and GraphQL bars have none.

use std::rc::Rc;

use gpui::{App, ClipboardItem, Entity, FocusHandle, WeakEntity, Window};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use pustman_actions::request::CopyAsCurl;
use text_input::TextInput;
use text_input::field_menu::{MenuExtension, entry};
use text_input::input::{Backspace, Paste, SelectAll};
use ui::prelude::*;
use variables::{DynamicValues, ScopeStack, SpanState, resolve, spans};

use crate::curl_paste::curl_command;
use crate::url_bar::UrlBar;

pub const PASTE_AS_CURL_ENTRY: &str = "Paste as cURL";
pub const COPY_AS_CURL_ENTRY: &str = "Copy as cURL";
pub const COPY_RESOLVED_URL_ENTRY: &str = "Copy resolved URL";
pub const ENCODE_SELECTION_ENTRY: &str = "Encode selection";
pub const DECODE_SELECTION_ENTRY: &str = "Decode selection";
pub const CLEAR_URL_ENTRY: &str = "Clear URL";

/// What Encode selection escapes: everything but the characters a URL component may
/// carry unescaped (RFC 3986 "unreserved") — `encodeURIComponent`'s set.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// The entries `bar`'s URL field appends to its context menu.
pub(crate) fn extension(bar: WeakEntity<UrlBar>) -> MenuExtension {
    Rc::new(move |menu, snapshot, field, window, cx| {
        let Some(bar) = bar.upgrade() else {
            return menu;
        };
        let input = bar.read(cx).url_input().clone();
        let scopes = bar.read(cx).scopes();
        let url = snapshot.text.clone();
        let selection = snapshot.selected_text.clone();
        let url_is_empty = url.is_empty();
        let mut menu = menu.separator();
        if window.is_action_available_in(&CopyAsCurl, field, cx) {
            let clipboard_is_curl = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| curl_command(&text).is_some());
            menu = entry(
                menu,
                PASTE_AS_CURL_ENTRY,
                Paste,
                clipboard_is_curl,
                field,
                cx,
            );
            menu = entry(menu, COPY_AS_CURL_ENTRY, CopyAsCurl, true, field, cx);
        }
        menu = menu.entry(COPY_RESOLVED_URL_ENTRY, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(resolved_url_without_secrets(
                &url, &scopes,
            )));
        });
        let encoded = (!selection.is_empty())
            .then(|| utf8_percent_encode(&selection, COMPONENT).to_string())
            .filter(|encoded| *encoded != selection);
        let decoded = percent_decode_str(&selection)
            .decode_utf8()
            .ok()
            .map(|decoded| decoded.into_owned())
            .filter(|decoded| *decoded != selection);
        menu = replace_selection_entry(menu, ENCODE_SELECTION_ENTRY, encoded, &input);
        menu = replace_selection_entry(menu, DECODE_SELECTION_ENTRY, decoded, &input);
        let field = field.clone();
        if url_is_empty {
            menu.disabled_entry(CLEAR_URL_ENTRY)
        } else {
            menu.entry(CLEAR_URL_ENTRY, move |_, window, cx| {
                clear(&field, window, cx)
            })
        }
    })
}

/// An entry that puts `replacement` over the selection; disabled when there is nothing
/// to replace it with.
fn replace_selection_entry(
    menu: ContextMenu,
    label: &'static str,
    replacement: Option<String>,
    input: &Entity<TextInput>,
) -> ContextMenu {
    let Some(replacement) = replacement else {
        return menu.disabled_entry(label);
    };
    let input = input.clone();
    menu.entry(label, move |_, window, cx| {
        input.update(cx, |input, cx| {
            input.replace_selection(&replacement, window, cx);
        });
    })
}

fn clear(field: &FocusHandle, window: &mut Window, cx: &mut App) {
    field.dispatch_action(&SelectAll, window, cx);
    field.dispatch_action(&Backspace, window, cx);
}

/// `template` with its `{{variables}}` substituted — except secrets, which stay as
/// `{{name}}` (AGENTS.md › Security): a placeholder that is a secret, or whose value
/// pulls one in, is copied literally. One that does not resolve stays literal too.
pub fn resolved_url_without_secrets(template: &str, scopes: &ScopeStack) -> String {
    let mut dynamics = DynamicValues::new();
    let mut resolved = String::with_capacity(template.len());
    let mut cursor = 0;
    for span in spans(template, scopes) {
        let Some(token) = template.get(span.range.clone()) else {
            continue;
        };
        resolved.push_str(template.get(cursor..span.range.start).unwrap_or_default());
        let substituted = match span.state {
            SpanState::Secret => None,
            _ => resolve(token, scopes, &mut dynamics)
                .ok()
                .filter(|result| result.secrets_used.is_empty())
                .map(|result| result.text),
        };
        resolved.push_str(substituted.as_deref().unwrap_or(token));
        cursor = span.range.end;
    }
    resolved.push_str(template.get(cursor..).unwrap_or_default());
    resolved
}

#[cfg(test)]
#[path = "url_context_menu_tests.rs"]
mod tests;
