//! "Use variable" tells a secret with a value from one without: the mask only when a
//! value exists here — a local value, or a keychain entry the editor's sources name —
//! and "no value", drawn as a warning, otherwise. The menu never reads a value either
//! way. The keychain is a `secrets::MemorySecretStore` standing in for the OS one.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, HttpRequest, MASK, Variable, VariableKind};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::NO_VALUE_LABEL;
use crate::RequestEditor;
use crate::variable_hover::SecretSources;

/// Obviously fake (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example";

fn secret(key: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: None,
        kind: VariableKind::Secret,
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

/// Two Global secrets: `stored_key`, which the keychain holds, and `gh_api_key`, which
/// it does not.
fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Global,
        vec![secret("gh_api_key"), secret("stored_key")],
    );
    scopes
}

fn stored_key() -> SecretKey {
    SecretKey::new("workspace-a", "globals", "stored_key").expect("the fixture key is valid")
}

/// The keychain as the wire hands it over: a key is named only for what it holds.
fn sources() -> SecretSources {
    let store = MemorySecretStore::new();
    store
        .set(&stored_key(), &SecretValue::new(FAKE_SECRET))
        .expect("the fixture secret stores");
    SecretSources {
        store: Arc::new(store),
        key_of: Arc::new(|kind, name| {
            (kind == ScopeKind::Global && name == "stored_key").then(stored_key)
        }),
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.auth = Auth::Bearer {
        token: Some(String::new()),
        extra: BTreeMap::new(),
    };
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_secret_sources(sources(), cx);
        })
    });
    draw_window(cx);
    let tab = cx
        .debug_bounds("request-tab-auth")
        .expect("the Auth tab is on screen");
    cx.simulate_click(tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn hint_of(editor: &Entity<RequestEditor>, cx: &VisualTestContext, name: &str) -> String {
    cx.read(|cx| {
        let tab = editor.read(cx).auth_tab().read(cx);
        let choice = tab
            .variable_choices()
            .into_iter()
            .find(|choice| choice.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"));
        tab.choice_hint(&choice)
    })
}

#[gpui::test]
fn test_a_secret_with_no_keychain_value_reads_no_value_not_the_mask(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);

    let missing = hint_of(&editor, cx, "gh_api_key");
    assert!(
        missing.starts_with(NO_VALUE_LABEL),
        "a secret nothing stores says so: {missing}"
    );
    assert!(
        !missing.contains(MASK),
        "the mask would claim a value: {missing}"
    );
    assert!(missing.contains("Secret") && missing.contains("Global"));

    let stored = hint_of(&editor, cx, "stored_key");
    assert!(
        stored.contains(MASK),
        "a stored secret keeps its mask: {stored}"
    );
    assert!(!stored.contains(NO_VALUE_LABEL));
    for hint in [&missing, &stored] {
        assert!(!hint.contains(FAKE_SECRET), "no value is ever shown");
    }

    // The open menu draws both hints.
    let control = cx
        .debug_bounds("auth-use-variable-token")
        .expect("the token field's Use variable control");
    cx.simulate_click(control.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(cx.debug_bounds("gh_api_key-hint").is_some());
    assert!(cx.debug_bounds("stored_key-hint").is_some());
}

#[gpui::test]
fn test_a_secret_turns_to_the_mask_once_its_value_is_stored(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx);
    assert!(hint_of(&editor, cx, "gh_api_key").starts_with(NO_VALUE_LABEL));

    let key = SecretKey::new("workspace-a", "globals", "gh_api_key").expect("valid");
    let store = MemorySecretStore::new();
    store
        .set(&key, &SecretValue::new(FAKE_SECRET))
        .expect("the secret stores");
    let sources = SecretSources {
        store: Arc::new(store),
        key_of: Arc::new(move |kind, name| {
            (kind == ScopeKind::Global && name == "gh_api_key").then(|| key.clone())
        }),
    };
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_secret_sources(sources, cx)));
    assert!(hint_of(&editor, cx, "gh_api_key").contains(MASK));
}
