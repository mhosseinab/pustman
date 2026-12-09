//! The JWT form driven through its real controls: the algorithm is chosen inside the
//! opened dropdown — by keyboard and by clicking an entry — and the "Sent to" line hides
//! a host that comes from a secret variable. Fixture values are obviously fake.

use std::collections::BTreeMap;

use api_model::{Auth, HttpRequest, JwtAlgorithm, JwtBearerAuth, Variable, VariableKind};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::TargetHost;
use crate::RequestEditor;
use crate::auth_tab::AuthTab;

/// A request tab sending to `url` with JWT Bearer auth, its Auth tab shown.
fn open_jwt_editor<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
) -> (
    Entity<RequestEditor>,
    Entity<AuthTab>,
    &'a mut VisualTestContext,
) {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = url.to_string();
    request.auth = Auth::JwtBearer(JwtBearerAuth {
        secret_or_key: "jwt-secret-REDACTED-example".to_string(),
        ..JwtBearerAuth::default()
    });
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    let strip_tab = cx
        .debug_bounds("request-tab-auth")
        .expect("the Auth tab is in the request tab strip");
    cx.simulate_click(strip_tab.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let auth_tab = cx.read(|cx| editor.read(cx).auth_tab().clone());
    (editor, auth_tab, cx)
}

fn draft_algorithm(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> JwtAlgorithm {
    match cx.read(|cx| editor.read(cx).draft().auth.clone()) {
        Auth::JwtBearer(auth) => auth.algorithm,
        other => panic!("the draft keeps the JWT kind, got {other:?}"),
    }
}

/// Click the algorithm control the way a user does, opening its dropdown.
fn open_algorithm_menu(tab: &Entity<AuthTab>, cx: &mut VisualTestContext) {
    let algorithm_button = cx
        .debug_bounds("auth-control-algorithm")
        .expect("the JWT form shows its algorithm picker");
    // The control column is wider than the button: click inside the button's left edge.
    let on_button = algorithm_button.origin + gpui::point(gpui::px(12.), gpui::px(8.));
    cx.simulate_click(on_button, Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        cx.read(|cx| tab.read(cx).forms.is_picker_open()),
        "clicking the algorithm control opens its menu"
    );
}

#[gpui::test]
fn test_arrowing_down_and_pressing_enter_in_the_algorithm_menu_changes_the_jwt_algorithm(
    cx: &mut TestAppContext,
) {
    let (editor, tab, cx) = open_jwt_editor(cx, "https://api.example.com/v1/orders");
    assert_eq!(draft_algorithm(&editor, cx), JwtAlgorithm::Hs256);
    open_algorithm_menu(&tab, cx);

    // HS256 is highlighted first; three steps down land on RS256.
    cx.simulate_keystrokes("down down down enter");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        draft_algorithm(&editor, cx),
        JwtAlgorithm::Rs256,
        "the highlighted entry's algorithm reaches the draft"
    );
    assert!(
        !cx.read(|cx| tab.read(cx).forms.is_picker_open()),
        "choosing an entry closes the menu"
    );
}

#[gpui::test]
fn test_escape_in_the_algorithm_menu_keeps_the_jwt_algorithm(cx: &mut TestAppContext) {
    let (editor, tab, cx) = open_jwt_editor(cx, "https://api.example.com/v1/orders");
    open_algorithm_menu(&tab, cx);

    cx.simulate_keystrokes("down escape");
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(draft_algorithm(&editor, cx), JwtAlgorithm::Hs256);
    assert!(!cx.read(|cx| tab.read(cx).forms.is_picker_open()));
}

#[gpui::test]
fn test_clicking_an_entry_in_the_algorithm_menu_changes_the_jwt_algorithm(cx: &mut TestAppContext) {
    let (editor, tab, cx) = open_jwt_editor(cx, "https://api.example.com/v1/orders");
    open_algorithm_menu(&tab, cx);

    let entry = cx.debug_bounds("ES384").expect("the open menu lists ES384");
    cx.simulate_click(entry.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        draft_algorithm(&editor, cx),
        JwtAlgorithm::Es384,
        "the clicked entry's algorithm reaches the draft"
    );
    assert!(!cx.read(|cx| tab.read(cx).forms.is_picker_open()));
}

#[gpui::test]
fn test_jwt_sent_to_line_hides_a_host_that_comes_from_a_secret_variable(cx: &mut TestAppContext) {
    let (editor, tab, cx) = open_jwt_editor(cx, "{{base_url}}/v1/orders");
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: "base_url".to_string(),
            // A workspace file never holds a secret's value (REQ-VAR-SHARE-02).
            value: None,
            kind: VariableKind::Secret,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    // The value lives only on this machine, the way the keychain supplies it.
    scopes.set_local_value("base_url", "https://internal.example.test");
    editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx));
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| tab.read(cx).forms.jwt_target_host.clone()),
        TargetHost::Secret,
        "the line says the host is hidden instead of naming it"
    );
    assert_eq!(cx.read(|cx| tab.read(cx).forms.jwt_target_host()), None);
    assert!(
        cx.debug_bounds("auth-jwt-sent-to").is_some(),
        "the JWT form still draws its Sent to line"
    );
}
