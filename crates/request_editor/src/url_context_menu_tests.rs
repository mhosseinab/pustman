//! The URL bar's right-click entries: what an HTTP tab's bar offers, that Paste as
//! cURL imports through the editor's own paste path, that Encode selection rewrites
//! only the selection, and that Copy resolved URL never carries a secret's value.

use std::collections::BTreeMap;

use api_model::{HttpRequest, Method, Variable, VariableKind};
use gpui::{
    ClipboardItem, Entity, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
    VisualTestContext,
};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{
    CLEAR_URL_ENTRY, COPY_AS_CURL_ENTRY, COPY_RESOLVED_URL_ENTRY, DECODE_SELECTION_ENTRY,
    ENCODE_SELECTION_ENTRY, PASTE_AS_CURL_ENTRY, resolved_url_without_secrets,
};
use crate::RequestEditor;

/// An obviously fake fixture secret.
const FAKE_SECRET: &str = "token-REDACTED-example";

const CURL_COMMAND: &str =
    "curl -X PUT 'https://api.example.com/items/7' -H 'Accept: application/json'";

fn variable(key: &str, value: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: Some(value.to_string()),
        kind: VariableKind::Default,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

fn open_editor<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
) -> (Entity<RequestEditor>, &'a mut VisualTestContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = url.to_string();
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _| window.activate_window());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx));
    });
    draw_window(cx);
    (editor, cx)
}

fn url_input(
    editor: &Entity<RequestEditor>,
    cx: &VisualTestContext,
) -> Entity<text_input::TextInput> {
    cx.read(|cx| editor.read(cx).url_bar().read(cx).url_input().clone())
}

fn right_click_url(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    let input = url_input(editor, cx);
    let Some(bounds) = cx.read(|cx| input.read(cx).text_bounds()) else {
        panic!("the URL field was painted");
    };
    let position = bounds.center();
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn entries(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Vec<(String, bool)> {
    let input = url_input(editor, cx);
    cx.read(|cx| {
        let Some(menu) = input.read(cx).context_menu() else {
            panic!("the menu is open");
        };
        menu.read(cx)
            .entries()
            .into_iter()
            .map(|(label, enabled)| (label.to_string(), enabled))
            .collect()
    })
}

fn click_entry(label: &'static str, cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(label) else {
        panic!("the {label} entry is on screen");
    };
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_the_http_url_bar_menu_adds_the_url_entries_after_the_standard_ones(
    cx: &mut TestAppContext,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(String::from("not a command")));
    let (editor, cx) = open_editor(cx, "https://example.com/a%20b");

    right_click_url(&editor, cx);

    let entries = entries(&editor, cx);
    let labels: Vec<&str> = entries.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Undo",
            "Redo",
            "Cut",
            "Copy",
            "Paste",
            "Select All",
            PASTE_AS_CURL_ENTRY,
            COPY_AS_CURL_ENTRY,
            COPY_RESOLVED_URL_ENTRY,
            ENCODE_SELECTION_ENTRY,
            DECODE_SELECTION_ENTRY,
            CLEAR_URL_ENTRY,
        ]
    );
    let enabled = |label: &str| {
        entries
            .iter()
            .find(|(entry, _)| entry == label)
            .is_some_and(|(_, enabled)| *enabled)
    };
    assert!(
        !enabled(PASTE_AS_CURL_ENTRY),
        "the clipboard holds no cURL command"
    );
    assert!(enabled(COPY_AS_CURL_ENTRY));
    assert!(!enabled(ENCODE_SELECTION_ENTRY), "nothing is selected");
    assert!(enabled(CLEAR_URL_ENTRY));
}

#[gpui::test]
fn test_paste_as_curl_fills_the_request(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx, "https://example.com/keep");
    cx.write_to_clipboard(ClipboardItem::new_string(CURL_COMMAND.to_string()));

    right_click_url(&editor, cx);
    click_entry(PASTE_AS_CURL_ENTRY, cx);

    let (method, url) = cx.read(|cx| {
        let bar = editor.read(cx).url_bar().read(cx);
        (bar.method().clone(), bar.url(cx))
    });
    assert_eq!(method, Method::Put);
    assert_eq!(url, "https://api.example.com/items/7");
}

#[gpui::test]
fn test_encode_selection_percent_encodes_only_the_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx, "https://example.com/?q=a b&c");
    let input = url_input(&editor, cx);
    let start = "https://example.com/?q=".len();
    let end = start + "a b&c".len();
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.set_selected_text_range(start..end, window, cx)
        })
    });
    draw_window(cx);

    right_click_url(&editor, cx);
    click_entry(ENCODE_SELECTION_ENTRY, cx);

    assert_eq!(
        cx.read(|cx| input.read(cx).text()),
        "https://example.com/?q=a%20b%26c"
    );
}

#[gpui::test]
fn test_copy_resolved_url_keeps_secrets_as_placeholders() {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![
            variable("host", "api.example.test"),
            Variable {
                key: String::from("token"),
                value: None,
                kind: VariableKind::Secret,
                enabled: true,
                description: None,
                extra: BTreeMap::new(),
            },
            // A plain variable whose value pulls the secret in.
            variable("auth", "Bearer {{token}}"),
        ],
    );
    scopes.set_local_value("token", FAKE_SECRET);

    let copied = resolved_url_without_secrets(
        "https://{{host}}/items?t={{token}}&a={{auth}}&u={{unknown}}",
        &scopes,
    );

    assert_eq!(
        copied,
        "https://api.example.test/items?t={{token}}&a={{auth}}&u={{unknown}}"
    );
    assert!(!copied.contains(FAKE_SECRET));
}
