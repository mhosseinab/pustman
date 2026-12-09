//! A pointer travelling from a `{{placeholder}}` toward its popover keeps the popover
//! open even where it crosses plain field text; a move along the field away from it
//! still closes it.

use std::collections::BTreeMap;

use api_model::{HttpRequest, Variable, VariableKind};
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px,
};
use ui::test_support::{draw_window, init_test};
use variables::{ScopeKind, ScopeStack};

use super::{SecretSources, VARIABLE_HOVER_TARGET_SELECTOR};
use crate::RequestEditor;

fn open_editor(cx: &mut TestAppContext) -> (Entity<RequestEditor>, &mut VisualTestContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.url = String::from("{{token}}/a/fairly/long/path/after/the/placeholder");
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    let mut scopes = ScopeStack::new();
    scopes.push(
        ScopeKind::Environment,
        vec![Variable {
            key: String::from("token"),
            value: Some(String::from("Ada")),
            kind: VariableKind::Default,
            enabled: true,
            description: None,
            extra: BTreeMap::new(),
        }],
    );
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_scopes(scopes, cx);
            editor.set_secret_sources(SecretSources::default(), cx);
        });
    });
    draw_window(cx);
    (editor, cx)
}

fn move_to(cx: &mut VisualTestContext, x: Pixels, y: Pixels) {
    cx.simulate_mouse_move(point(x, y), None::<MouseButton>, Modifiers::default());
    cx.run_until_parked();
    draw_window(cx);
}

fn hover_open(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> bool {
    cx.read(|cx| {
        editor
            .read(cx)
            .url_bar()
            .read(cx)
            .hover()
            .read(cx)
            .hovered()
            .is_some()
    })
}

fn field(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(VARIABLE_HOVER_TARGET_SELECTOR)
        .expect("the URL field's hover wrapper paints")
}

#[gpui::test]
fn test_a_diagonal_move_toward_the_popover_keeps_it_open(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx);
    let bounds = field(cx);
    move_to(cx, bounds.left() + px(4.), bounds.top() + px(2.));
    assert!(
        hover_open(&editor, cx),
        "hovering {{token}} opens the hover"
    );

    // Down and to the right, over the path text, on the way to the popover below.
    move_to(cx, bounds.left() + px(150.), bounds.bottom() - px(1.));
    assert!(
        hover_open(&editor, cx),
        "crossing plain text toward the popover keeps it open"
    );
}

#[gpui::test]
fn test_a_move_along_the_field_away_from_the_popover_closes_it(cx: &mut TestAppContext) {
    let (editor, cx) = open_editor(cx);
    let bounds = field(cx);
    move_to(cx, bounds.left() + px(4.), bounds.top() + px(2.));
    assert!(
        hover_open(&editor, cx),
        "hovering {{token}} opens the hover"
    );

    move_to(cx, bounds.left() + px(150.), bounds.top() + px(2.));
    assert!(
        !hover_open(&editor, cx),
        "moving sideways onto plain text closes it"
    );
}
