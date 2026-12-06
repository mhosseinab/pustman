//! The Explorer panel of Figma 110:8333: its row grid, the type column and the
//! panel's fold and width, which persist app-wide.

use gpui::{Focusable, Modifiers, MouseButton, TestAppContext, point, px};
use workspace::pane_splits::{GRAPHQL_EXPLORER_WIDTH_DEFAULT, GraphQlExplorerLayout};

use super::{
    EXPLORER_RESIZE_SELECTOR, EXPLORER_SELECTOR, EXPLORER_TOGGLE_SELECTOR, ExplorerRow,
    fit_type_name,
};
use crate::graphql_builder_view::BUILDER_CHECK_PREFIX;
use crate::graphql_redesign_test_support::{
    bounds_of, click, countries_request, open_with_schema, painted, press, settle,
};

fn check_left(cx: &mut gpui::VisualTestContext, key: &str) -> f32 {
    f32::from(bounds_of(cx, format!("{BUILDER_CHECK_PREFIX}{key}")).left())
}

#[gpui::test]
fn test_checkboxes_share_a_column_per_depth_with_or_without_a_chevron(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query { continents { code } }", ""));
    // Tall enough that every row this test measures is drawn.
    cx.simulate_resize(gpui::size(px(1280.), px(1600.)));
    editor.update(cx, |editor, cx| {
        editor.explorer().clone().update(cx, |explorer, cx| {
            explorer.expanded.insert(String::from("Query/country"));
            explorer.rebuild(cx);
        })
    });
    settle(cx);
    let rows: Vec<ExplorerRow> =
        editor.read_with(cx, |editor, cx| editor.explorer().read(cx).rows().to_vec());
    let leaf = rows.iter().any(|row| {
        matches!(row, ExplorerRow::Field { key, expandable: false, .. } if key.as_ref() == "Query/country/code")
    });
    let branch = rows.iter().any(|row| {
        matches!(row, ExplorerRow::Field { key, expandable: true, .. } if key.as_ref() == "Query/country/continent")
    });
    assert!(
        leaf && branch,
        "the fixture has a leaf and a branch under country"
    );
    let parent = check_left(cx, "Query/country");
    let sibling = check_left(cx, "Query/countries");
    let leaf = check_left(cx, "Query/country/code");
    let branch = check_left(cx, "Query/country/continent");
    let argument = f32::from(
        bounds_of(
            cx,
            String::from("graphql-builder-arg-glyph-Query/country(code)"),
        )
        .left(),
    );
    assert!(
        (parent - sibling).abs() < 0.5,
        "depth 1 lines up: {parent} vs {sibling}"
    );
    assert!(
        (leaf - branch).abs() < 0.5,
        "a leaf (no chevron) and a branch line up: {leaf} vs {branch}"
    );
    assert!(
        (argument - leaf).abs() < 0.5,
        "an argument row's $ glyph lines up with its sibling fields' checkboxes: {argument} vs {leaf}"
    );
    assert!(
        (leaf - parent - 16.).abs() < 0.5,
        "each level indents 16 px: {parent} -> {leaf}"
    );
}

#[test]
fn test_type_truncation_never_cuts_a_word() {
    assert_eq!(fit_type_name("Country", 20), "Country");
    assert_eq!(fit_type_name("CollectionConnectionEdge", 20), "Collection…");
    assert_eq!(
        fit_type_name("ProductVariantConnection!", 20),
        "ProductVariant…"
    );
    assert_eq!(
        fit_type_name("[ProductVariantConnection!]!", 20),
        "[ProductVariant…"
    );
    for (ty, max) in [
        ("MoneyV2ProductPriceRange", 12),
        ("snake_case_type_name_here", 10),
        ("[[Nested]!]!", 6),
    ] {
        let fitted = fit_type_name(ty, max);
        let kept = fitted.trim_end_matches('…');
        assert!(fitted.chars().count() <= max, "{fitted:?} fits {max}");
        let rest = ty.get(kept.len()..).unwrap_or_default();
        let next = rest.chars().next();
        let last = kept.chars().last();
        let at_boundary = match (last, next) {
            (Some(last), Some(next)) => {
                !last.is_alphanumeric()
                    || !next.is_alphanumeric()
                    || (next.is_uppercase() && (last.is_lowercase() || last.is_ascii_digit()))
            }
            _ => true,
        };
        assert!(at_boundary, "{ty:?} cut to {fitted:?} mid-word");
    }
}

#[gpui::test]
fn test_collapse_and_width_persist_app_wide(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx, countries_request("query {\n  \n}", ""));
    assert!(
        painted(cx, crate::graphql_schema_bar::SCHEMA_STATUS_SELECTOR),
        "the schema line sits under the header"
    );
    let wide = bounds_of(cx, EXPLORER_SELECTOR.to_string());
    assert!(
        (f32::from(wide.size.width) - GRAPHQL_EXPLORER_WIDTH_DEFAULT).abs() < 1.,
        "the panel opens at its default width ({:?})",
        wide.size.width
    );

    // Drag the right border 60 px wider.
    let handle = bounds_of(cx, EXPLORER_RESIZE_SELECTOR.to_string()).center();
    let target = point(handle.x + px(60.), handle.y);
    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(handle.x + px(30.), handle.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    settle(cx);
    let layout = cx.update(|_, cx| GraphQlExplorerLayout::get(cx));
    assert!(
        (layout.width_px - (GRAPHQL_EXPLORER_WIDTH_DEFAULT + 60.)).abs() < 4.,
        "the drag is stored: {}",
        layout.width_px
    );
    let dragged = bounds_of(cx, EXPLORER_SELECTOR.to_string());
    assert!(dragged.size.width > wide.size.width + px(50.));

    // A double click on the border resets it.
    let handle = bounds_of(cx, EXPLORER_RESIZE_SELECTOR.to_string()).center();
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: handle,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: MouseButton::Left,
        position: handle,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    settle(cx);
    let reset = cx.update(|_, cx| GraphQlExplorerLayout::get(cx).width_px);
    assert_eq!(reset, GRAPHQL_EXPLORER_WIDTH_DEFAULT, "double-click resets");

    // The fold key folds the panel to its rail and the fold is stored.
    let focus = editor.read_with(cx, |editor, cx| {
        editor.query_input().read(cx).focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "secondary-shift-e");
    assert!(cx.update(|_, cx| GraphQlExplorerLayout::get(cx).collapsed));
    let rail = bounds_of(cx, EXPLORER_SELECTOR.to_string());
    assert!(
        (f32::from(rail.size.width) - 32.).abs() < 1.,
        "a 32 px rail ({:?})",
        rail.size.width
    );

    // A second GraphQL tab opens folded too.
    let (second, cx) = {
        let request = countries_request("{ countries { code } }", "");
        let editor = cx.update(|window, cx| {
            gpui::AppContext::new(cx, |cx| {
                crate::graphql_editor::GraphQlEditor::new(request, window, cx)
            })
        });
        (editor, cx)
    };
    assert!(second.read_with(cx, |editor, cx| editor.explorer().read(cx).is_collapsed()));

    // The rail's button opens it again.
    click(cx, EXPLORER_TOGGLE_SELECTOR.to_string());
    assert!(!cx.update(|_, cx| GraphQlExplorerLayout::get(cx).collapsed));
}
