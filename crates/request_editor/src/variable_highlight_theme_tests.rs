//! A placeholder's colour comes from the active theme, so a theme switch repaints the
//! spans in the new theme's colours without any edit or scope change.

use std::collections::BTreeMap;

use api_model::{Variable, VariableKind};
use gpui::{TestAppContext, VisualTestContext};
use settings::SettingsStore;
use ui::prelude::ActiveTheme;
use ui::test_support::init_test;
use variables::{ScopeKind, ScopeStack};

use crate::RequestEditor;

#[gpui::test]
fn variable_highlight_follows_a_theme_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        SettingsStore::reload(cx, Some(r#"{ "theme": "light" }"#)).unwrap();
    });
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("{{host}}/users");
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("host"),
            value: Some(String::from("example.test")),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_scopes(scopes, cx)));
    let url_colour = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            editor
                .read(cx)
                .url_bar()
                .read(cx)
                .url_input()
                .read(cx)
                .highlights()
                .first()
                .and_then(|(_, style)| style.color)
        })
    };
    let light_green = cx.update(|_, cx| cx.theme().colors().variable_resolved);
    assert_eq!(url_colour(cx), Some(light_green));

    cx.update(|_, cx| SettingsStore::reload(cx, Some(r#"{ "theme": "dark" }"#)).unwrap());
    cx.run_until_parked();
    let dark_green = cx.update(|_, cx| cx.theme().colors().variable_resolved);
    assert_ne!(
        light_green, dark_green,
        "the themes must differ for this test to mean anything"
    );
    assert_eq!(
        url_colour(cx),
        Some(dark_green),
        "the URL's {{host}} must repaint in the dark theme's green"
    );
}
