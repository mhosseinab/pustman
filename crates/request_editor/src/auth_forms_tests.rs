//! The Auth tab's Digest, AWS Signature v4 and JWT Bearer forms, driven the way
//! a user drives them: the type picker lists the three kinds, typing into a form's
//! fields reaches the request draft, the JWT algorithm picker changes the auth, and
//! every credential field starts masked behind its reveal toggle.

use api_model::{Auth, AwsSigV4Auth, DigestAuth, HttpRequest, JwtAlgorithm, JwtBearerAuth};
use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use text_input::TextInput;
use ui::test_support::{draw_window, init_test};

use super::FormFieldId;
use crate::RequestEditor;
use crate::auth_tab::{AuthTab, AuthType};

/// Obviously fake fixture credentials, so secret scanners and reviewers do not trip.
const FAKE_PASSWORD: &str = "password-REDACTED-example";
const FAKE_SECRET_KEY: &str = "secret-REDACTED-example";
const FAKE_SESSION_TOKEN: &str = "session-REDACTED-example";
const FAKE_JWT_SECRET: &str = "jwt-secret-REDACTED-example";

/// A request tab carrying `auth`, on the app's real init order, with its Auth tab shown.
fn open_editor(
    cx: &mut TestAppContext,
    auth: Auth,
) -> (
    Entity<RequestEditor>,
    Entity<AuthTab>,
    &mut VisualTestContext,
) {
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = "https://api.example.com/v1/orders".to_string();
    request.auth = auth;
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

/// The request draft's auth — what every form edit must reach.
fn draft_auth(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Auth {
    cx.read(|cx| editor.read(cx).draft().auth.clone())
}

/// The input behind one form field.
fn input_of(
    tab: &Entity<AuthTab>,
    field: FormFieldId,
    cx: &VisualTestContext,
) -> Entity<TextInput> {
    cx.read(|cx| tab.read(cx).forms.input(field).clone())
}

/// Type `text` into `field`, the way a user does: focus it, then type.
fn type_into(tab: &Entity<AuthTab>, field: FormFieldId, cx: &mut VisualTestContext, text: &str) {
    let input = input_of(tab, field, cx);
    cx.update(|window, cx| {
        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
    });
    draw_window(cx);
    cx.simulate_input(text);
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn test_picker_offers_digest_sigv4_jwt(cx: &mut TestAppContext) {
    for (auth_type, label) in [
        (AuthType::Digest, "Digest auth"),
        (AuthType::AwsSigV4, "AWS Signature"),
        (AuthType::JwtBearer, "JWT Bearer"),
    ] {
        assert!(
            AuthType::PICKER_TYPES.contains(&auth_type),
            "the type picker lists {label}"
        );
        assert_eq!(auth_type.label(), label, "the picker names the kind");
    }

    let (editor, tab, cx) = open_editor(cx, Auth::None);
    for (auth_type, control) in [
        (AuthType::Digest, "auth-control-realm"),
        (AuthType::AwsSigV4, "auth-control-region"),
        (AuthType::JwtBearer, "auth-control-payload"),
    ] {
        tab.update(cx, |tab, cx| tab.set_auth_type(auth_type, cx));
        cx.run_until_parked();
        draw_window(cx);
        assert!(
            cx.debug_bounds(control).is_some(),
            "picking {auth_type:?} shows its form ({control})"
        );
        let picked = draft_auth(&editor, cx);
        let matches_kind = match auth_type {
            AuthType::Digest => matches!(picked, Auth::Digest(_)),
            AuthType::AwsSigV4 => matches!(picked, Auth::AwsSigV4(_)),
            AuthType::JwtBearer => matches!(picked, Auth::JwtBearer(_)),
            _ => false,
        };
        assert!(
            matches_kind,
            "picking {auth_type:?} hands the draft that kind, got {picked:?}"
        );
    }
    assert!(
        cx.debug_bounds("auth-control-sent-to").is_some(),
        "the JWT form names the host the token is sent to (#352.2)"
    );
    assert_eq!(
        cx.read(|cx| tab.read(cx).forms.jwt_target_host()),
        Some("api.example.com".to_string()),
        "the host comes from the request URL"
    );
}

#[gpui::test]
fn test_sigv4_form_edits_region_and_service(cx: &mut TestAppContext) {
    let (editor, tab, cx) = open_editor(cx, Auth::AwsSigV4(AwsSigV4Auth::default()));
    assert!(
        cx.debug_bounds("auth-control-service").is_some(),
        "the SigV4 form shows its service row"
    );

    type_into(&tab, FormFieldId::SigV4Region, cx, "{{aws_region}}");
    type_into(&tab, FormFieldId::SigV4Service, cx, "execute-api");

    let Auth::AwsSigV4(auth) = draft_auth(&editor, cx) else {
        panic!("the draft keeps the SigV4 kind");
    };
    assert_eq!(
        auth.region, "{{aws_region}}",
        "the region field takes a variable reference as typed"
    );
    assert_eq!(auth.service, "execute-api", "the service reaches the draft");
    assert!(!auth.unsigned_payload(), "the payload is signed by default");

    tab.update(cx, |tab, cx| tab.set_sigv4_unsigned_payload(true, cx));
    cx.run_until_parked();
    let Auth::AwsSigV4(auth) = draft_auth(&editor, cx) else {
        panic!("the draft keeps the SigV4 kind");
    };
    assert!(
        auth.unsigned_payload(),
        "the Unsigned payload toggle reaches the draft (#353.3)"
    );
    assert_eq!(auth.region, "{{aws_region}}", "the toggle keeps the region");
}

#[gpui::test]
fn test_jwt_algorithm_change_updates_auth(cx: &mut TestAppContext) {
    let jwt = JwtBearerAuth {
        payload: "{\"sub\": \"{{user_id}}\"}".to_string(),
        ..JwtBearerAuth::default()
    };
    let (editor, tab, cx) = open_editor(cx, Auth::JwtBearer(jwt));
    let algorithm_button = cx
        .debug_bounds("auth-control-algorithm")
        .expect("the JWT form shows its algorithm picker");
    // The control column is wider than the button: click inside the button's left edge.
    let on_button = algorithm_button.origin + gpui::point(gpui::px(12.), gpui::px(8.));
    cx.simulate_click(on_button, Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.read(|cx| tab.read(cx).forms.is_picker_open()),
        "clicking the algorithm control opens its menu"
    );

    tab.update(cx, |tab, cx| tab.set_jwt_algorithm(JwtAlgorithm::Rs256, cx));
    cx.run_until_parked();
    draw_window(cx);
    let Auth::JwtBearer(auth) = draft_auth(&editor, cx) else {
        panic!("the draft keeps the JWT kind");
    };
    assert_eq!(
        auth.algorithm,
        JwtAlgorithm::Rs256,
        "the chosen algorithm reaches the draft"
    );
    assert_eq!(
        auth.payload, "{\"sub\": \"{{user_id}}\"}",
        "changing the algorithm keeps the claims"
    );

    assert_eq!(
        cx.read(|cx| tab.read(cx).forms.payload_error()),
        None,
        "a payload with a variable inside a string is valid JSON"
    );
    let payload = cx.read(|cx| tab.read(cx).forms.payload_area().clone());
    let payload_box = cx
        .debug_bounds("auth-control-payload")
        .expect("the JWT form shows its payload area");
    cx.simulate_click(payload_box.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.update(|window, cx| payload.read(cx).focus_handle(cx).is_focused(window)),
        "clicking the payload area focuses it for typing"
    );
    payload.update(cx, |area, cx| area.set_text("{\n  \"sub\": 1,,\n}", cx));
    cx.run_until_parked();
    draw_window(cx);
    let error = cx
        .read(|cx| tab.read(cx).forms.payload_error())
        .expect("invalid claims show an inline error");
    assert!(
        error.contains("line 2"),
        "the error names where the JSON breaks: {error}"
    );
    assert!(
        cx.debug_bounds("auth-payload-error").is_some(),
        "the error shows under the payload"
    );
    let Auth::JwtBearer(auth) = draft_auth(&editor, cx) else {
        panic!("the draft keeps the JWT kind");
    };
    assert_eq!(
        auth.payload, "{\n  \"sub\": 1,,\n}",
        "invalid JSON never blocks the edit"
    );

    // A non-ASCII variable name: the column is the byte column serde_json counts, as
    // if the reference were a `0` of the same byte length.
    let with_variable = "{\"n\": {{ünï}},,}";
    let byte_twin = format!("{{\"n\": 0{},,}}", " ".repeat("{{ünï}}".len() - 1));
    let expected_column = serde_json::from_str::<serde_json::Value>(&byte_twin)
        .expect_err("the twin is invalid JSON too")
        .column();
    payload.update(cx, |area, cx| area.set_text(with_variable, cx));
    cx.run_until_parked();
    let error = cx
        .read(|cx| tab.read(cx).forms.payload_error())
        .expect("invalid claims show an inline error");
    assert!(
        error.contains(&format!("column {expected_column})")),
        "the column counts the reference's bytes: {error}"
    );

    // An invalid custom header under an empty payload still shows its own error.
    payload.update(cx, |area, cx| area.set_text("", cx));
    let header = cx.read(|cx| tab.read(cx).forms.header_area().clone());
    header.update(cx, |area, cx| area.set_text("{\n  \"kid\": 1,,\n}", cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        cx.read(|cx| tab.read(cx).forms.payload_error()),
        None,
        "an empty payload is not flagged while the form is filled in"
    );
    let error = cx
        .read(|cx| tab.read(cx).forms.header_error())
        .expect("an invalid header shows an inline error even with no claims yet");
    assert!(
        error.contains("line 2") && error.contains("header"),
        "the header error names where its JSON breaks: {error}"
    );
    assert!(
        cx.debug_bounds("auth-header-error").is_some(),
        "the error shows under the header area"
    );
}

#[gpui::test]
fn test_secret_fields_masked_by_default(cx: &mut TestAppContext) {
    let digest = DigestAuth {
        username: "user-example".to_string(),
        password: FAKE_PASSWORD.to_string(),
        ..DigestAuth::default()
    };
    let (_editor, tab, cx) = open_editor(cx, Auth::Digest(digest));
    tab.update(cx, |tab, cx| {
        tab.forms.sigv4.secret_key = FAKE_SECRET_KEY.to_string();
        tab.forms.sigv4.session_token = Some(FAKE_SESSION_TOKEN.to_string());
        tab.forms.jwt.secret_or_key = FAKE_JWT_SECRET.to_string();
        tab.forms.fill_all(cx);
    });
    cx.run_until_parked();

    for field in [
        FormFieldId::DigestPassword,
        FormFieldId::SigV4SecretKey,
        FormFieldId::SigV4SessionToken,
        FormFieldId::JwtSecret,
    ] {
        let input = input_of(&tab, field, cx);
        let (masked, value, display) = cx.read(|cx| {
            let input = input.read(cx);
            (input.is_masked(), input.text(), input.display_text())
        });
        assert!(masked, "{field:?} is masked by default");
        assert!(!value.is_empty(), "{field:?} holds its value");
        assert!(
            !display.contains(&value),
            "{field:?} never shows its value while masked"
        );
    }
    for field in [
        FormFieldId::DigestUsername,
        FormFieldId::SigV4Region,
        FormFieldId::JwtHeaderPrefix,
    ] {
        let input = input_of(&tab, field, cx);
        assert!(
            !cx.read(|cx| input.read(cx).is_masked()),
            "{field:?} is not a credential and stays clear"
        );
    }

    // The reveal toggle beside the Digest password, by keyboard-reachable click.
    let reveal = cx
        .debug_bounds("auth-reveal-password")
        .expect("the password has a reveal toggle");
    cx.simulate_click(reveal.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
    let input = input_of(&tab, FormFieldId::DigestPassword, cx);
    let (masked, display) = cx.read(|cx| {
        let input = input.read(cx);
        (input.is_masked(), input.display_text())
    });
    assert!(!masked, "revealing shows the password");
    assert_eq!(display, FAKE_PASSWORD, "the revealed field keeps its value");

    cx.simulate_click(reveal.center(), Modifiers::none());
    cx.run_until_parked();
    let input = input_of(&tab, FormFieldId::DigestPassword, cx);
    assert!(
        cx.read(|cx| input.read(cx).is_masked()),
        "hiding masks the password again"
    );
    let Auth::Digest(auth) = cx.read(|cx| tab.read(cx).auth()) else {
        panic!("the tab keeps the Digest kind");
    };
    assert_eq!(
        auth.password, FAKE_PASSWORD,
        "revealing and hiding never change the value"
    );

    // The reveal toggle sits inside the frame: a secret row is as wide as any other.
    let password_row = cx
        .debug_bounds("auth-control-password")
        .expect("the password row");
    let username_row = cx
        .debug_bounds("auth-control-username")
        .expect("the username row");
    assert_eq!(
        password_row.size.width, username_row.size.width,
        "secret rows line up with the other rows"
    );

    // A revealed credential is masked again when the user switches away and back.
    cx.simulate_click(reveal.center(), Modifiers::none());
    cx.run_until_parked();
    let input = input_of(&tab, FormFieldId::DigestPassword, cx);
    assert!(!cx.read(|cx| input.read(cx).is_masked()), "revealed again");
    tab.update(cx, |tab, cx| tab.set_auth_type(AuthType::Basic, cx));
    tab.update(cx, |tab, cx| tab.set_auth_type(AuthType::Digest, cx));
    cx.run_until_parked();
    draw_window(cx);
    let input = input_of(&tab, FormFieldId::DigestPassword, cx);
    let (masked, value) = cx.read(|cx| {
        let input = input.read(cx);
        (input.is_masked(), input.text())
    });
    assert!(masked, "switching the type away masks the password again");
    assert_eq!(value, FAKE_PASSWORD, "and keeps its value");
}
