//! The text area's cached layout bakes its colours in, so it must reshape when the
//! theme or the highlights change even though the text did not.

use std::sync::Arc;

use gpui::{HighlightStyle, TestAppContext, VisualTestContext};
use settings::SettingsStore;
use ui::prelude::ActiveTheme;
use ui::test_support::{draw_window, init_test};

use super::TextArea;
use crate::init;

fn shaped_with(area: &gpui::Entity<TextArea>, cx: &mut VisualTestContext) -> (u64, *const ()) {
    area.read_with(cx, |area, _| area.shaped_style.get())
        .unwrap_or((u64::MAX, std::ptr::null()))
}

#[gpui::test]
fn text_area_redraws_with_new_theme_colours_after_a_theme_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
        SettingsStore::reload(cx, Some(r#"{ "theme": "light" }"#)).unwrap();
    });
    let (area, cx) = cx.add_window_view(|window, cx| {
        let mut area = TextArea::new(window, cx);
        area.set_text("{ \"id\": 1 }", cx);
        area
    });
    draw_window(cx);
    let light = cx.update(|_, cx| Arc::as_ptr(cx.theme()).cast::<()>());
    assert_eq!(shaped_with(&area, cx).1, light);

    cx.update(|_, cx| SettingsStore::reload(cx, Some(r#"{ "theme": "dark" }"#)).unwrap());
    draw_window(cx);
    let dark = cx.update(|_, cx| Arc::as_ptr(cx.theme()).cast::<()>());
    assert_ne!(light, dark, "the setting must switch the active theme");
    assert_eq!(
        shaped_with(&area, cx).1,
        dark,
        "the same text must be reshaped with the dark theme's colours"
    );
}

#[gpui::test]
fn set_highlights_redraws_without_a_text_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test(cx);
        init(cx);
    });
    let (area, cx) = cx.add_window_view(|window, cx| {
        let mut area = TextArea::new(window, cx);
        area.set_text("{{host}}/users", cx);
        area
    });
    draw_window(cx);
    let before = shaped_with(&area, cx).0;

    area.update_in(cx, |area, _, cx| {
        let green = cx.theme().colors().variable_resolved;
        area.set_highlights(
            vec![(
                0..8,
                HighlightStyle {
                    color: Some(green),
                    ..HighlightStyle::default()
                },
            )],
            cx,
        );
    });
    draw_window(cx);
    assert_ne!(
        shaped_with(&area, cx).0,
        before,
        "new highlights must reshape the unchanged text"
    );
}
