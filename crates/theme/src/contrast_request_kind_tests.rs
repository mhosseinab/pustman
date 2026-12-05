//! The GraphQL request-kind badge is text: its token holds 4.5:1 against every
//! layer a History or collections row draws it on — the panel, the surface, and a
//! hovered or selected row.

use gpui::Hsla;

use crate::{Theme, ThemeRegistry, contrast_ratio};

type Background = (&'static str, fn(&Theme) -> Hsla);

const ROW_BACKGROUNDS: &[Background] = &[
    ("colors.background", |theme| theme.colors().background),
    ("colors.surface_background", |theme| {
        theme.colors().surface_background
    }),
    ("colors.panel_background", |theme| {
        theme.colors().panel_background
    }),
    ("colors.ghost_element_hover", |theme| {
        theme.colors().ghost_element_hover
    }),
    ("colors.element_selected", |theme| {
        theme.colors().element_selected
    }),
];

#[test]
fn test_graphql_badge_text_holds_4_5_to_1_on_every_row_background() {
    let registry = ThemeRegistry::bundled().expect("the bundled themes parse");
    for theme in registry.themes() {
        let theme: &Theme = theme;
        for (name, background) in ROW_BACKGROUNDS {
            let ratio = contrast_ratio(theme.status().request_graphql, background(theme));
            assert!(
                ratio >= 4.5,
                "{}: status.request_graphql on {name} is {ratio:.2}:1 against the 4.5:1 text minimum",
                theme.name(),
            );
        }
    }
}
