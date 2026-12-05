//! The WebSocket Settings tab driven by keyboard in a real editor: what a user types,
//! Enter, Escape, blur and Reset do to the request's saved settings.

use std::collections::BTreeMap;
use std::time::Duration;

use api_model::{Auth, ItemId, WebSocketRequest};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use websocket_client::connection_settings::WebSocketSettings;

use super::SettingField;
use crate::websocket_editor::{SETTINGS_TAB_INDEX, WebSocketEditor};
use ui::prelude::TabBarEvent;

fn request() -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url: String::from("ws://127.0.0.1:1/"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn open_settings(cx: &mut TestAppContext) -> (Entity<WebSocketEditor>, &mut VisualTestContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(problems.is_empty(), "{problems:?}");
    });
    let (editor, cx) = cx.add_window_view(|window, cx| WebSocketEditor::new(request(), window, cx));
    cx.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.active_tab = SETTINGS_TAB_INDEX;
            cx.notify();
        });
    });
    draw_window(cx);
    (editor, cx)
}

/// Focus `field`, replace its text with `text` by typing, then press `key`.
fn type_into(
    editor: &Entity<WebSocketEditor>,
    field: SettingField,
    text: &str,
    key: &str,
    cx: &mut VisualTestContext,
) {
    cx.update(|window, cx| {
        let tab = editor.read(cx).settings_tab.clone();
        let input = tab.read(cx).input(field).cloned().expect("the field");
        input.update(cx, |input, cx| input.set_text("", cx));
        window.focus(&input.read(cx).focus_handle(cx), cx);
    });
    draw_window(cx);
    cx.simulate_input(text);
    cx.simulate_keystrokes(key);
    draw_window(cx);
}

fn saved(editor: &Entity<WebSocketEditor>, cx: &mut VisualTestContext) -> WebSocketSettings {
    cx.read(|cx| WebSocketSettings::from_request_settings(editor.read(cx).draft.settings.as_ref()))
}

fn field_text(
    editor: &Entity<WebSocketEditor>,
    field: SettingField,
    cx: &mut VisualTestContext,
) -> String {
    cx.read(|cx| {
        let tab = editor.read(cx).settings_tab.read(cx);
        tab.input(field).expect("the field").read(cx).text()
    })
}

#[gpui::test]
fn settings_tab_saves_values(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    type_into(&editor, SettingField::HandshakeTimeout, "5000", "enter", cx);
    type_into(&editor, SettingField::ReconnectAttempts, "3", "enter", cx);
    // The last one saves on blur: focus moves to the URL bar without Enter.
    type_into(&editor, SettingField::MaxMessageSize, "1024", "end", cx);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.focus_url_bar(window, cx)));
    draw_window(cx);
    assert_eq!(
        saved(&editor, cx),
        WebSocketSettings {
            handshake_timeout: Some(Duration::from_millis(5000)),
            reconnect_attempts: 3,
            max_message_size: Some(1024),
        }
    );
    assert!(cx.read(|cx| editor.read(cx).draft != editor.read(cx).saved));

    // Reset to defaults clears all three and leaves the request without settings.
    cx.update(|_window, cx| {
        let tab = editor.read(cx).settings_tab.clone();
        tab.update(cx, |tab, cx| tab.reset(cx));
    });
    draw_window(cx);
    assert_eq!(saved(&editor, cx), WebSocketSettings::default());
    assert_eq!(cx.read(|cx| editor.read(cx).draft.settings.clone()), None);
    for field in SettingField::ALL {
        assert_eq!(field_text(&editor, field, cx), "");
    }
}

#[gpui::test]
fn negative_or_zero_size_is_rejected_inline(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    type_into(&editor, SettingField::MaxMessageSize, "2048", "enter", cx);
    for invalid in ["0", "-5", "abc"] {
        type_into(&editor, SettingField::MaxMessageSize, invalid, "enter", cx);
        let error = cx.read(|cx| {
            editor
                .read(cx)
                .settings_tab
                .read(cx)
                .error(SettingField::MaxMessageSize)
        });
        assert_eq!(
            error,
            Some("Must be a whole number greater than 0, or empty for no limit."),
            "{invalid:?} must be rejected"
        );
        assert_eq!(saved(&editor, cx).max_message_size, Some(2048));
    }
    type_into(&editor, SettingField::HandshakeTimeout, "0", "enter", cx);
    assert_eq!(saved(&editor, cx).handshake_timeout, None);

    // Escape reverts the field to the last valid value and drops the error.
    type_into(&editor, SettingField::MaxMessageSize, "0", "escape", cx);
    assert_eq!(
        field_text(&editor, SettingField::MaxMessageSize, cx),
        "2048"
    );
    let error = cx.read(|cx| {
        editor
            .read(cx)
            .settings_tab
            .read(cx)
            .error(SettingField::MaxMessageSize)
    });
    assert_eq!(error, None);
}

#[gpui::test]
fn defaults_shown_when_unset(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    for field in SettingField::ALL {
        assert_eq!(field_text(&editor, field, cx), "", "{field:?} inherits");
    }
    let timeout = http_engine::SendSettings::default().timeout.as_millis();
    assert_eq!(
        SettingField::HandshakeTimeout.placeholder(),
        format!("Inherit ({timeout})")
    );
    assert_eq!(SettingField::ReconnectAttempts.placeholder(), "0");
    assert_eq!(SettingField::MaxMessageSize.placeholder(), "No limit");
    // Committing empty fields changes nothing: the request stays without settings.
    type_into(&editor, SettingField::HandshakeTimeout, "", "enter", cx);
    assert_eq!(cx.read(|cx| editor.read(cx).draft.settings.clone()), None);
    assert!(cx.read(|cx| editor.read(cx).draft == editor.read(cx).saved));
}

#[gpui::test]
fn leaving_the_tab_saves_typed_text_into_the_draft(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    // Typed with neither Enter nor blur: switching tabs must still save all three.
    type_into(&editor, SettingField::HandshakeTimeout, "250", "end", cx);
    cx.update(|_window, cx| {
        let tab = editor.read(cx).settings_tab.clone();
        for (field, text) in [
            (SettingField::ReconnectAttempts, "2"),
            (SettingField::MaxMessageSize, "64"),
        ] {
            let input = tab.read(cx).input(field).cloned().expect("the field");
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        let tab_bar = editor.read(cx).tab_bar.clone();
        tab_bar.update(cx, |_, cx| cx.emit(TabBarEvent::Selected { index: 0 }));
    });
    draw_window(cx);
    let expected = WebSocketSettings {
        handshake_timeout: Some(Duration::from_millis(250)),
        reconnect_attempts: 2,
        max_message_size: Some(64),
    };
    assert_eq!(saved(&editor, cx), expected);
    assert_eq!(
        cx.read(|cx| crate::websocket_editor::websocket_settings_of(&editor.read(cx).draft)),
        expected,
        "a connect uses the draft's settings"
    );
}

#[gpui::test]
fn out_of_range_and_signed_values_are_rejected_and_valid_ones_canonical(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    let error = |field, cx: &mut VisualTestContext| {
        cx.read(|cx| editor.read(cx).settings_tab.read(cx).error(field))
    };
    type_into(&editor, SettingField::MaxMessageSize, "+5", "enter", cx);
    assert!(error(SettingField::MaxMessageSize, cx).is_some());
    type_into(
        &editor,
        SettingField::HandshakeTimeout,
        "600001",
        "enter",
        cx,
    );
    assert!(error(SettingField::HandshakeTimeout, cx).is_some());
    type_into(&editor, SettingField::ReconnectAttempts, "101", "enter", cx);
    assert!(error(SettingField::ReconnectAttempts, cx).is_some());
    assert_eq!(saved(&editor, cx), WebSocketSettings::default());

    type_into(
        &editor,
        SettingField::HandshakeTimeout,
        "0600000",
        "enter",
        cx,
    );
    assert_eq!(
        field_text(&editor, SettingField::HandshakeTimeout, cx),
        "600000"
    );
    assert_eq!(
        saved(&editor, cx).handshake_timeout,
        Some(Duration::from_millis(600_000))
    );
}

#[gpui::test]
fn escape_reverts_only_a_field_with_something_to_revert(cx: &mut TestAppContext) {
    let (editor, cx) = open_settings(cx);
    let has_revert = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            editor
                .read(cx)
                .settings_tab
                .read(cx)
                .has_revert(SettingField::MaxMessageSize, cx)
        })
    };
    assert!(
        !has_revert(cx),
        "an untouched field lets Escape reach Cancel"
    );
    type_into(&editor, SettingField::MaxMessageSize, "12", "end", cx);
    assert!(
        has_revert(cx),
        "an edited field keeps Escape for its revert"
    );
}
