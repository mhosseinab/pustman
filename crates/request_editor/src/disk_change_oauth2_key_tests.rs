//! A rebuilt Auth tab keeps the editor's workspace key: a cURL import, its
//! undo and a Reload from disk each build a new Auth tab, and its OAuth 2.0 token status,
//! Clear and Get token must keep naming the workspace the tab's sends do. Fixture tokens
//! are obviously fake.

use gpui::{ClipboardItem, Entity, Modifiers, OperatingSystem, TestAppContext, VisualTestContext};
use http_engine::FakeTransport;
use secrets::SecretStore;
use ui::test_support::draw_window;

use crate::RequestEditor;
use crate::auth_tab::AuthTab;
use crate::oauth2_form::tests::{
    client_credentials, get_new_token, open_editor, status, token_reply,
};
use api_model::OAuth2Grant;

const WORKSPACE_A: &str = "workspace-a-under-test";
/// `ui::components::banner::banner_action_selector("Imported a cURL command")`.
const UNDO_ACTION: &str = "banner-action-Imported a cURL command";
const CURL_COMMAND: &str = "curl 'https://api.example.test/v1/imported'";

fn paste_keys(cx: &VisualTestContext) -> &'static str {
    let os = cx.read(|cx| cx.platform_info().os);
    if os == OperatingSystem::Mac {
        "cmd-v"
    } else {
        "ctrl-v"
    }
}

fn auth_tab(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Entity<AuthTab> {
    cx.read(|cx| editor.read(cx).auth_tab().clone())
}

fn assert_token_shown(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext, after: &str) {
    draw_window(cx);
    let tab = auth_tab(editor, cx);
    let shown = status(&tab, cx);
    assert!(
        shown.starts_with("Bearer token valid until "),
        "after {after} the rebuilt Auth tab still shows workspace A's token, got {shown:?}"
    );
}

#[gpui::test]
fn test_curl_import_undo_and_reload_keep_the_auth_tabs_workspace_key(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, token_reply());
    let opened = open_editor(cx, &transport, client_credentials(), None);
    let (editor, client, secrets, cx) = (opened.editor, opened.client, opened.secrets, opened.cx);
    cx.update(|_, cx| {
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    editor.update(cx, |editor, cx| {
        editor.bind_installation_key(Some(WORKSPACE_A.to_string()), cx);
    });
    get_new_token(&auth_tab(&editor, cx), cx);
    assert_token_shown(&editor, cx, "obtaining");
    let original = cx.read(|cx| editor.read(cx).draft().clone());
    let key = cx
        .read(|cx| {
            client.read(cx).oauth2_token_key_in(
                Some(WORKSPACE_A),
                &original.id,
                &OAuth2Grant::ClientCredentials,
            )
        })
        .expect("workspace A's key");
    assert!(secrets.get(&key).is_ok(), "stored under workspace A");

    // A cURL import rebuilds the Auth tab for a request of its own; its Undo rebuilds it
    // again over the original request, whose token must still show.
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)));
    cx.write_to_clipboard(ClipboardItem::new_string(CURL_COMMAND.to_string()));
    cx.simulate_keystrokes(paste_keys(cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_ne!(
        cx.read(|cx| editor.read(cx).draft().url.clone()),
        original.url,
        "the import replaced the request"
    );
    let undo = cx
        .debug_bounds(UNDO_ACTION)
        .expect("the import offers Undo");
    cx.simulate_click(undo.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().id),
        original.id,
        "Undo brought the original request back"
    );
    assert_token_shown(&editor, cx, "a cURL import and its Undo");

    // A Reload from disk rebuilds the Auth tab once more.
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_from_disk(original.clone(), false, window, cx)
        });
    });
    cx.run_until_parked();
    assert_token_shown(&editor, cx, "a Reload from disk");

    // Clear on the rebuilt tab deletes workspace A's entry.
    let tab = auth_tab(&editor, cx);
    tab.update(cx, |tab, cx| tab.confirm_clear_oauth2_token(cx));
    cx.run_until_parked();
    assert!(
        secrets.get(&key).is_err(),
        "Clear deleted workspace A's entry"
    );
    assert_eq!(status(&tab, cx), "No token");
}
