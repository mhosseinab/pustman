//! The user's settings are merged before the theme initialises, so the very first
//! layout already draws the user's theme — not the default for one watcher tick.

use gpui::TestAppContext;
use theme::Appearance;
use ui::prelude::ActiveTheme;

use super::{init_settings_with, init_theme};

#[gpui::test]
fn user_theme_is_active_when_the_theme_initialises(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_settings_with(cx, Some(r#"{ "theme": "dark" }"#));
        init_theme(cx);
        assert_eq!(
            cx.theme().appearance(),
            Appearance::Dark,
            "the user's dark theme must be active before anything is laid out"
        );
    });
}
