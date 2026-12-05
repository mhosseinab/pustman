//! "Use variable" on the Auth tab's masked credential fields: the control opens a
//! menu of the variables the request's scope stack resolves — name, kind and source,
//! never a value — choosing one sets the field to `{{name}}` (shown in clear, as a lone
//! reference holds no secret), and "New secret variable…" binds the field to the name
//! the variables editor answers with. Every value here is obviously fake.

use api_model::{Auth, HttpRequest, Variable, VariableKind};
use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use pustman_actions::variables::VariableCreated;
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{CredentialSlot, NEW_SECRET_VARIABLE_LABEL, VariableBindings, VariableChoice};
use crate::RequestEditor;
use crate::auth_tab::{AuthField, AuthType};

const FAKE_SECRET: &str = "secret-REDACTED-example";
const FAKE_LOCAL_SECRET: &str = "local-secret-REDACTED-example";
const BASE_URL: &str = "https://api.dev.example.test";

fn variable(key: &str, value: Option<&str>, kind: VariableKind) -> Variable {
    Variable {
        key: key.to_string(),
        value: value.map(str::to_string),
        kind,
        enabled: true,
        description: None,
        extra: Default::default(),
    }
}

/// Globals under an environment that shadows one of them.
fn scopes() -> ScopeStack {
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Global,
        vec![
            variable("page_size", Some("20"), VariableKind::Default),
            variable(
                "base_url",
                Some("https://global.example.test"),
                VariableKind::Default,
            ),
        ],
    );
    scopes.push(
        ScopeKind::Environment,
        vec![
            variable("base_url", Some(BASE_URL), VariableKind::Default),
            variable("api_key", None, VariableKind::Secret),
        ],
    );
    scopes.set_local_value("api_key", FAKE_LOCAL_SECRET);
    scopes
}

/// A Bearer request whose token is `token`, its Auth tab on screen.
fn open<'a>(
    cx: &'a mut TestAppContext,
    token: &str,
) -> (Entity<RequestEditor>, &'a mut VisualTestContext) {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.auth = Auth::Bearer {
        token: Some(token.to_string()),
        extra: Default::default(),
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
            editor.set_environment_name(Some("Development".to_string()), cx);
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

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn token_field(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> (String, String) {
    cx.read(|cx| {
        let input = editor
            .read(cx)
            .auth_tab()
            .read(cx)
            .bearer_token_input()
            .clone();
        let input = input.read(cx);
        (input.text(), input.display_text())
    })
}

#[gpui::test]
fn test_the_picker_lists_in_scope_variables_with_kind_and_source_and_no_values(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = open(cx, FAKE_SECRET);
    let choices = cx.read(|cx| editor.read(cx).auth_tab().read(cx).variable_choices());
    assert_eq!(
        choices,
        vec![
            VariableChoice {
                name: "api_key".to_string(),
                secret: true,
                source: "Development".to_string(),
            },
            VariableChoice {
                name: "base_url".to_string(),
                secret: false,
                source: "Development".to_string(),
            },
            VariableChoice {
                name: "page_size".to_string(),
                secret: false,
                source: "Global".to_string(),
            },
        ],
        "each name once, by its winning binding"
    );

    click(cx, "auth-use-variable-token");
    assert!(
        cx.read(|cx| editor
            .read(cx)
            .auth_tab()
            .read(cx)
            .variable_menu()
            .is_some()),
        "the control opens the menu"
    );
    for choice in &choices {
        let hint = choice.hint();
        assert!(
            cx.debug_bounds(choice.name.clone().leak()).is_some(),
            "{} is listed",
            choice.name
        );
        assert!(
            cx.debug_bounds(format!("{}-hint", choice.name).leak())
                .is_some(),
            "{} shows its kind and source",
            choice.name
        );
        for value in [
            FAKE_LOCAL_SECRET,
            BASE_URL,
            "20",
            "https://global.example.test",
        ] {
            assert!(!hint.contains(value), "{hint} shows no value");
        }
    }
    assert!(choices[0].hint().contains(api_model::MASK));
    assert!(choices[0].hint().contains("Secret"));
    assert!(cx.debug_bounds(NEW_SECRET_VARIABLE_LABEL).is_some());
}

#[gpui::test]
fn test_choosing_a_variable_sets_the_field_to_its_reference_in_clear(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, FAKE_SECRET);
    let (_, display) = token_field(&editor, cx);
    assert!(
        !display.contains("REDACTED"),
        "a literal token stays masked: {display}"
    );

    click(cx, "auth-use-variable-token");
    click(cx, "api_key");

    let (text, display) = token_field(&editor, cx);
    assert_eq!(text, "{{api_key}}");
    assert_eq!(display, "{{api_key}}", "a lone reference shows in clear");
    let auth = cx.read(|cx| editor.read(cx).draft().auth.clone());
    assert_eq!(
        auth,
        Auth::Bearer {
            token: Some("{{api_key}}".to_string()),
            extra: Default::default(),
        },
        "the draft follows the field"
    );
}

#[gpui::test]
fn test_a_masked_field_shows_only_a_lone_reference_in_clear(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "{{api_key}}");
    assert_eq!(token_field(&editor, cx).1, "{{api_key}}");
    for masked in ["abc{{x}}", "plain-REDACTED-example"] {
        cx.update(|_, cx| {
            let input = editor
                .read(cx)
                .auth_tab()
                .read(cx)
                .bearer_token_input()
                .clone();
            input.update(cx, |input, cx| input.set_text(masked, cx));
        });
        let (_, display) = token_field(&editor, cx);
        assert_eq!(
            display.chars().count(),
            masked.chars().count(),
            "one mask per character"
        );
        assert!(!display.contains(masked), "{masked} is masked");
    }
}

#[gpui::test]
fn test_new_secret_variable_binds_the_field_to_the_saved_name(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    click(cx, "auth-use-variable-token");
    click(cx, NEW_SECRET_VARIABLE_LABEL);

    let ticket = cx
        .read(|cx| {
            cx.try_global::<VariableBindings>()
                .and_then(|bindings| bindings.pending.as_ref().map(|pending| pending.ticket))
        })
        .expect("the field waits under a ticket");
    // A stale answer for another ticket binds nothing.
    cx.dispatch_action(VariableCreated {
        ticket: ticket + 1,
        name: "other".to_string(),
    });
    cx.run_until_parked();
    assert_eq!(token_field(&editor, cx).0, "");

    // The variables editor's answer once the new row is saved.
    cx.dispatch_action(VariableCreated {
        ticket,
        name: "new_token".to_string(),
    });
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        token_field(&editor, cx),
        ("{{new_token}}".into(), "{{new_token}}".into())
    );
}

/// Whether the Bearer token field holds the keyboard.
fn token_focused(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let input = editor
            .read(cx)
            .auth_tab()
            .read(cx)
            .bearer_token_input()
            .clone();
        input.read(cx).focus_handle(cx).is_focused(window)
    })
}

/// Whether the token's "Use variable" control holds the keyboard.
fn control_focused(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let tab = editor.read(cx).auth_tab().read(cx);
        tab.variable_picker
            .focus_of(CredentialSlot::Tab(AuthField::BearerToken))
            .is_some_and(|handle| handle.is_focused(window))
    })
}

#[gpui::test]
fn test_a_pick_puts_the_cursor_in_the_field_and_escape_returns_it_to_the_control(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = open(cx, FAKE_SECRET);
    click(cx, "auth-use-variable-token");
    click(cx, "api_key");
    assert!(
        token_focused(&editor, cx),
        "a pick focuses the field it filled"
    );

    click(cx, "auth-use-variable-token");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        control_focused(&editor, cx),
        "Escape hands focus back to the control"
    );
}

#[gpui::test]
fn test_an_answer_after_the_auth_type_changed_binds_nothing(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    click(cx, "auth-use-variable-token");
    click(cx, NEW_SECRET_VARIABLE_LABEL);
    let ticket = cx
        .read(|cx| {
            cx.try_global::<VariableBindings>()
                .and_then(|bindings| bindings.pending.as_ref().map(|pending| pending.ticket))
        })
        .expect("the field waits under a ticket");
    cx.update(|_, cx| {
        let tab = editor.read(cx).auth_tab().clone();
        tab.update(cx, |tab, cx| tab.set_auth_type(AuthType::Basic, cx));
    });

    cx.dispatch_action(VariableCreated {
        ticket,
        name: "new_token".to_string(),
    });
    cx.run_until_parked();

    assert_eq!(
        token_field(&editor, cx).0,
        "",
        "the hidden field is not filled"
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().auth.clone()),
        Auth::Basic {
            username: None,
            password: None,
            extra: Default::default(),
        },
        "nothing reaches the auth the user switched to"
    );
}
