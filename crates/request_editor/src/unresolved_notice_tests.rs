//! One problem, one notice: a secret with no value is said in exactly one place for
//! each state of a send. Before a send the variable line says it and offers "Set it…";
//! a held-back send raises the warning bar, which offers "Set <name>" beside "Send
//! anyway" while the line keeps only the chip; a send that failed on the secret leaves
//! it to the response's error panel and its "Set <name>" button. Every check is what
//! the user sees — which controls are on screen and where — driven by the real
//! `request::Send` keystroke and real clicks, against a `secrets::MemorySecretStore`
//! standing in for the OS keychain.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, HttpRequest, ItemId, Variable, VariableKind};
use gpui::{
    AppContext, Bounds, Entity, Focusable, Modifiers, OperatingSystem, Pixels, TestAppContext,
    VisualTestContext, px,
};
use http_engine::{FakeTransport, HttpClient};
use pustman_actions::environment::EditSecret;
use response_viewer::set_secret::set_button_selector;
use secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};
use workspace::Workspace;

use super::{SEND_ANYWAY_SELECTOR, UNRESOLVED_WARNING_SELECTOR};
use crate::RequestEditor;
use crate::graphql_editor::GraphQlEditor;
use crate::send::{INLINE_ERROR_SELECTOR, set_http_client};
use crate::variable_hover::SecretSources;
use crate::variable_line::{EntryState, VARIABLE_LINE_SELECTOR};

const WORKSPACE_ID: &str = "workspace-a";
const SCOPE_ID: &str = "globals";

/// Obviously fake (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example";

/// The control that fixes `token`, wherever the one notice showing it puts it.
const FIX_TOKEN: &str = "variable-fix-token";

/// One Global secret, `token`, with no local value: its only value is the keychain's.
fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Global,
        vec![Variable {
            key: String::from("token"),
            value: None,
            kind: VariableKind::Secret,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    scopes
}

fn token_key() -> SecretKey {
    SecretKey::new(WORKSPACE_ID, SCOPE_ID, "token").expect("the fixture key is valid")
}

/// The keychain as the app's wire hands it to an editor: a key is named only for an
/// entry the keychain holds, so with `stored` false the secret has no value anywhere.
fn sources(stored: bool) -> SecretSources {
    let store = MemorySecretStore::new();
    if stored {
        store
            .set(&token_key(), &SecretValue::new(FAKE_SECRET))
            .expect("the fixture secret stores");
    }
    SecretSources {
        store: Arc::new(store),
        key_of: Arc::new(move |kind, name| {
            (stored && kind == ScopeKind::Global && name == "token").then(token_key)
        }),
    }
}

fn bearer_request() -> HttpRequest {
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.test/user");
    request.auth = Auth::Bearer {
        token: Some(String::from("{{token}}")),
        extra: BTreeMap::new(),
    };
    request
}

fn init(cx: &mut TestAppContext, transport: &FakeTransport) -> Rc<RefCell<Vec<String>>> {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    let edited = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
        let edited = edited.clone();
        cx.on_action(move |action: &EditSecret, _cx| edited.borrow_mut().push(action.name.clone()));
    });
    edited
}

/// An HTTP tab using the Global secret, with nothing stored for it.
fn open_http<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
) -> (
    Entity<RequestEditor>,
    Rc<RefCell<Vec<String>>>,
    &'a mut VisualTestContext,
) {
    let edited = init(cx, transport);
    let (editor, cx) =
        cx.add_window_view(|window, cx| RequestEditor::new(bearer_request(), window, cx));
    cx.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_secret_sources(sources(false), cx);
            editor.focus_url_bar(window, cx);
        });
    });
    draw_window(cx);
    (editor, edited, cx)
}

fn send_keys(cx: &VisualTestContext) -> &'static str {
    if cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

fn send(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(send_keys(cx));
    cx.run_until_parked();
    draw_window(cx);
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    outer.contains(&inner.center())
}

fn panel_set_button(cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(set_button_selector("token").leak())
}

#[gpui::test]
fn test_before_a_send_the_variable_line_is_the_one_notice_for_a_missing_secret(
    cx: &mut TestAppContext,
) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let (editor, edited, cx) = open_http(cx, &transport);

    // An edit re-checks the draft but never raises the bar on its own.
    cx.simulate_input("x");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.debug_bounds(UNRESOLVED_WARNING_SELECTOR).is_none(),
        "no bar before a send: the line already says it"
    );
    let state = cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == "token")
            .map(|entry| entry.state.clone())
    });
    assert!(
        matches!(state, Some(EntryState::Unresolved { .. })),
        "the line names the missing secret"
    );
    let fix = cx.debug_bounds(FIX_TOKEN).expect("the line offers Set it…");
    let line = cx
        .debug_bounds(VARIABLE_LINE_SELECTOR)
        .expect("the variable line is on screen");
    assert!(inside(fix, line), "the fix sits on the line");
    assert!(
        fix.size.height >= px(20.),
        "Set it… is a real button, not a text link ({:?})",
        fix.size
    );

    click(cx, FIX_TOKEN);
    assert_eq!(*edited.borrow(), vec![String::from("token")]);
}

#[gpui::test]
fn test_a_held_back_send_offers_set_and_send_anyway_in_one_bar(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let (_editor, edited, cx) = open_http(cx, &transport);

    send(cx);
    assert!(transport.requests().is_empty(), "the send is held back");
    let bar = cx
        .debug_bounds(UNRESOLVED_WARNING_SELECTOR)
        .expect("the held-back send raises the bar");
    let fix = cx
        .debug_bounds(FIX_TOKEN)
        .expect("one control on screen fixes the secret");
    assert!(
        inside(fix, bar),
        "the fix is the bar's own Set button — the line leaves it to the bar"
    );
    let send_anyway = cx
        .debug_bounds(SEND_ANYWAY_SELECTOR)
        .expect("Send anyway is still offered");
    assert!(inside(send_anyway, bar));

    click(cx, FIX_TOKEN);
    assert_eq!(
        *edited.borrow(),
        vec![String::from("token")],
        "the bar's Set opens the secret's own row"
    );
}

#[gpui::test]
fn test_send_anyway_on_a_missing_secret_shows_its_failure_once(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let (editor, _edited, cx) = open_http(cx, &transport);

    send(cx);
    click(cx, SEND_ANYWAY_SELECTOR);
    assert!(
        transport.requests().is_empty(),
        "an unresolved secret is never sent as an empty string"
    );
    assert!(
        cx.read(|cx| editor.read(cx).inline_error().is_some()),
        "the failure is the editor's state, as before"
    );
    assert!(
        cx.debug_bounds(INLINE_ERROR_SELECTOR).is_none(),
        "the URL row leaves the failure to the panel"
    );
    assert!(cx.debug_bounds(UNRESOLVED_WARNING_SELECTOR).is_none());
    assert!(
        cx.debug_bounds(FIX_TOKEN).is_none(),
        "the line keeps only the chip while the panel offers the fix"
    );
    let set = panel_set_button(cx).expect("the panel offers Set token");
    assert!(
        set.size.height >= px(26.),
        "Set token is a full-size button ({:?})",
        set.size
    );
}

#[gpui::test]
fn test_a_held_back_send_replaces_the_previous_secret_failure(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let (editor, _edited, cx) = open_http(cx, &transport);
    send(cx);
    click(cx, SEND_ANYWAY_SELECTOR);
    assert!(panel_set_button(cx).is_some());

    send(cx);
    assert!(
        cx.debug_bounds(UNRESOLVED_WARNING_SELECTOR).is_some(),
        "the new attempt raises the bar"
    );
    assert!(
        panel_set_button(cx).is_none(),
        "the earlier failure's panel does not repeat what the bar says"
    );
    assert!(cx.read(|cx| editor.read(cx).inline_error().is_none()));
    assert!(cx.debug_bounds(SEND_ANYWAY_SELECTOR).is_some());
}

#[gpui::test]
fn test_the_bar_and_the_line_clear_once_the_secret_is_stored(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, "{}");
    let (editor, _edited, cx) = open_http(cx, &transport);
    send(cx);
    assert!(cx.read(|cx| editor.read(cx).unresolved_warning().is_some()));

    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_secret_sources(sources(true), cx)
        })
    });
    draw_window(cx);
    assert!(
        cx.read(|cx| editor.read(cx).unresolved_warning().is_none()),
        "the bar goes once the keychain holds the value"
    );
    assert!(cx.debug_bounds(UNRESOLVED_WARNING_SELECTOR).is_none());
    let state = cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == "token")
            .map(|entry| entry.state.clone())
    });
    assert!(matches!(
        state,
        Some(EntryState::Resolved { secret: true, .. })
    ));
}

#[gpui::test]
fn test_the_graphql_bar_clears_once_the_secret_is_stored(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, r#"{"data":{}}"#);
    let _edited = init(cx, &transport);
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Viewer"),
        url: String::from("https://example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::Bearer {
            token: Some(String::from("{{token}}")),
            extra: BTreeMap::new(),
        },
        query: String::from("{ viewer { login } }"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes(), cx);
            editor.set_secret_sources(sources(false), cx);
        });
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        let focus = editor.read(cx).query_input().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        editor
    });
    draw_window(cx);

    send(cx);
    assert!(
        cx.read(|cx| editor.read(cx).unresolved_warning().is_some()),
        "the held-back GraphQL send raises the bar"
    );
    assert!(
        cx.debug_bounds(FIX_TOKEN).is_some(),
        "the bar offers Set token"
    );

    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_secret_sources(sources(true), cx)
        })
    });
    draw_window(cx);
    assert!(
        cx.read(|cx| editor.read(cx).unresolved_warning().is_none()),
        "setting the secret takes the bar down without another send"
    );
    let resolved = cx.read(|cx| {
        editor.read(cx).variable_line().iter().any(|entry| {
            entry.name == "token" && matches!(entry.state, EntryState::Resolved { .. })
        })
    });
    assert!(resolved, "the line resolves the secret");
}
