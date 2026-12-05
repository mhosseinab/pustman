//! The schema Explorer beside the query editor.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, GraphQlRequest, ItemId};
use gpui::{AppContext, Entity, Focusable, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient};
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{ExplorerRow, ExplorerState};
use crate::graphql_editor::GraphQlEditor;
use crate::send::set_http_client;

const COUNTRIES: &str =
    include_str!("../../http_engine/tests/fixtures/graphql/countries_introspection.json");

fn open_with_schema(cx: &mut TestAppContext) -> (Entity<GraphQlEditor>, &mut VisualTestContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query {\n  \n}"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(
        explorer_state(&editor, cx),
        ExplorerState::NoSchema,
        "before a fetch the Explorer offers to fetch"
    );
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    (editor, cx)
}

fn explorer_state(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> ExplorerState {
    editor.read_with(cx, |editor, cx| editor.explorer().read(cx).state().clone())
}

fn labels(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, cx| {
        editor
            .explorer()
            .read(cx)
            .rows()
            .iter()
            .map(ExplorerRow::label)
            .collect()
    })
}

fn selected_label(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |editor, cx| {
        let explorer = editor.explorer().read(cx);
        let index = explorer.selected_index()?;
        explorer.rows().get(index).map(ExplorerRow::label)
    })
}

fn focus_tree(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let focus = editor.read(cx).explorer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
}

/// Press `key` and wait for its effects.
fn press(cx: &mut VisualTestContext, key: &str) {
    press_key(cx, key);
    cx.run_until_parked();
    draw_window(cx);
}

/// Move the selection down to the row labelled `label`.
fn select(editor: &Entity<GraphQlEditor>, cx: &mut VisualTestContext, label: &str) {
    for _ in 0..40 {
        if selected_label(editor, cx).as_deref() == Some(label) {
            return;
        }
        press(cx, "down");
    }
    panic!("no row {label:?} in {:?}", labels(editor, cx));
}

#[gpui::test]
fn explorer_lists_root_operation_types(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    assert_eq!(explorer_state(&editor, cx), ExplorerState::Loaded);
    let rows = labels(&editor, cx);
    assert_eq!(
        rows.first().map(String::as_str),
        Some("QUERY 6"),
        "the Query root heads the tree with its field count: {rows:?}"
    );
    assert!(
        rows.contains(&String::from("country(code: ID!): Country")),
        "a root field shows its arguments and return type: {rows:?}"
    );
    assert!(rows.contains(&String::from("MUTATION 0")), "{rows:?}");
    assert!(rows.contains(&String::from("SUBSCRIPTION 0")), "{rows:?}");
    assert!(
        cx.debug_bounds(super::EXPLORER_SELECTOR).is_some(),
        "the Explorer is drawn beside the query editor"
    );
}

#[gpui::test]
fn enter_inserts_field_with_required_args(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    editor.update_in(cx, |editor, window, cx| {
        editor
            .query_input()
            .update(cx, |area, cx| area.move_caret_to(10, window, cx))
    });
    focus_tree(&editor, cx);
    select(&editor, cx, "country(code: ID!): Country");

    press(cx, "enter");

    let query = editor.read_with(cx, |editor, _| editor.draft().query.clone());
    assert_eq!(
        query, "query {\n  country(code: $code)\n}",
        "Enter inserts the field at the caret with its required argument as a variable"
    );
}

#[gpui::test]
fn search_filters_fields(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    cx.update(|window, cx| {
        let search = editor.read(cx).explorer().read(cx).search_input().clone();
        let focus = search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw_window(cx);
    cx.simulate_input("contin");
    cx.run_until_parked();
    draw_window(cx);

    let rows = labels(&editor, cx);
    assert!(
        rows.iter().any(|row| row.starts_with("continent(")),
        "a matching field stays: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.starts_with("continents(")),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.starts_with("country(")),
        "a field that does not match is hidden: {rows:?}"
    );
    assert_eq!(
        rows.first().map(String::as_str),
        Some("QUERY 2"),
        "{rows:?}"
    );
}

#[gpui::test]
fn explorer_is_keyboard_navigable(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    focus_tree(&editor, cx);
    select(&editor, cx, "country(code: ID!): Country");

    press(cx, "right");
    let rows = labels(&editor, cx);
    assert!(
        rows.contains(&String::from("code: ID! (argument)")),
        "Right expands the field into its arguments: {rows:?}"
    );
    assert!(
        rows.contains(&String::from("capital: String")),
        "and its return type's fields: {rows:?}"
    );

    press(cx, "down");
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("code: ID! (argument)"),
        "Down moves into the expanded field"
    );
    press(cx, "left");
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("country(code: ID!): Country"),
        "Left steps out to the parent"
    );
    press(cx, "left");
    assert!(
        !labels(&editor, cx).contains(&String::from("code: ID! (argument)")),
        "Left on an expanded field collapses it"
    );

    press(cx, "/");
    let search_focused = cx.update(|window, cx| {
        editor
            .read(cx)
            .explorer()
            .read(cx)
            .search_input()
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    });
    assert!(search_focused, "/ focuses the search field");
}

/// A GraphQL tab over `transport` (and the schema cache `store`, when given), not fetched.
fn open_tab<'a>(
    cx: &'a mut TestAppContext,
    transport: &FakeTransport,
    store: Option<Arc<std::sync::Mutex<storage::LocalStore>>>,
) -> (
    Entity<Workspace>,
    Entity<GraphQlEditor>,
    &'a mut VisualTestContext,
) {
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client, cx);
        if let Some(store) = store {
            crate::graphql_schema_bar::install_schema_store(store, cx);
        }
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    let editor = add_tab(&workspace, cx);
    (workspace, editor, cx)
}

fn add_tab(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<GraphQlEditor> {
    let request = GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Countries"),
        url: String::from("https://countries.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("query {\n  \n}"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    };
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| GraphQlEditor::new(request, window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    editor
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    // The wrapper spans the column; its button sits at the left edge.
    let target = gpui::point(bounds.left() + gpui::px(6.), bounds.center().y);
    cx.simulate_click(target, gpui::Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn record_events(
    editor: &Entity<GraphQlEditor>,
    cx: &mut VisualTestContext,
) -> std::rc::Rc<std::cell::RefCell<Vec<super::ExplorerEvent>>> {
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|_window, cx| {
        let explorer = editor.read(cx).explorer().clone();
        let sink = events.clone();
        cx.subscribe(&explorer, move |_, event, _| {
            sink.borrow_mut().push(event.clone())
        })
        .detach();
    });
    events
}

#[gpui::test]
fn tab_opened_with_a_cached_schema_shows_the_tree(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let mut store = storage::LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the store migrates");
    let store = Arc::new(std::sync::Mutex::new(store));
    let (workspace, first, cx) = open_tab(cx, &transport, Some(store));
    first.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();

    let second = add_tab(&workspace, cx);

    assert_eq!(explorer_state(&second, cx), ExplorerState::Loaded);
    assert!(
        labels(&second, cx).contains(&String::from("country(code: ID!): Country")),
        "a tab opened onto a cached schema shows its tree: {:?}",
        labels(&second, cx)
    );
}

#[gpui::test]
fn insert_without_a_caret_lands_inside_the_query_selection_set(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    focus_tree(&editor, cx);
    select(&editor, cx, "country(code: ID!): Country");

    press(cx, "enter");

    let query = editor.read_with(cx, |editor, _| editor.draft().query.clone());
    assert_eq!(query, "query {\n  country(code: $code)\n}");
    let (focused, caret) = cx.update(|window, cx| {
        let area = editor.read(cx).query_input().read(cx);
        (
            area.focus_handle(cx).is_focused(window),
            area.selected_range(),
        )
    });
    assert!(focused, "the query editor takes focus after an insert");
    assert_eq!(caret, 30..30, "the caret sits after the inserted text");

    press(cx, "secondary-z");
    let query = editor.read_with(cx, |editor, _| editor.draft().query.clone());
    assert_eq!(query, "query {\n  \n}", "undo restores the original query");
}

#[gpui::test]
fn collapsing_a_field_keeps_the_selection_on_it(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    focus_tree(&editor, cx);
    select(&editor, cx, "country(code: ID!): Country");
    press(cx, "right");
    press(cx, "down");
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("code: ID! (argument)")
    );

    cx.update(|_window, cx| {
        let explorer = editor.read(cx).explorer().clone();
        explorer.update(cx, |explorer, cx| {
            explorer.expanded.remove("Query/country");
            explorer.rebuild(cx);
        });
    });

    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("country(code: ID!): Country"),
        "the hidden argument's field keeps the selection"
    );
}

#[gpui::test]
fn search_hiding_the_selection_selects_its_ancestor_or_the_first_match(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    focus_tree(&editor, cx);
    select(&editor, cx, "country(code: ID!): Country");
    press(cx, "right");
    select(&editor, cx, "capital: String");
    let search = editor.read_with(cx, |editor, cx| {
        editor.explorer().read(cx).search_input().clone()
    });
    cx.update(|window, cx| {
        let focus = search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_input("country");
    cx.run_until_parked();
    assert_eq!(
        selected_label(&editor, cx).as_deref(),
        Some("country(code: ID!): Country"),
        "the hidden field's surviving parent is selected"
    );

    for _ in 0.."country".len() {
        press(cx, "backspace");
    }
    cx.simulate_input("continents");
    cx.run_until_parked();
    let selected = selected_label(&editor, cx).unwrap_or_default();
    assert!(
        selected.starts_with("continents("),
        "with nothing related left the first match is selected: {selected:?}"
    );
}

#[gpui::test]
fn no_schema_offers_fetch_and_its_button_asks_for_one(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 200, COUNTRIES);
    let (_workspace, editor, cx) = open_tab(cx, &transport, None);
    assert_eq!(explorer_state(&editor, cx), ExplorerState::NoSchema);
    let events = record_events(&editor, cx);

    click(cx, super::EXPLORER_FETCH_SELECTOR);

    assert_eq!(*events.borrow(), vec![super::ExplorerEvent::FetchSchema]);
    assert_eq!(explorer_state(&editor, cx), ExplorerState::Loaded);
}

#[gpui::test]
fn failed_introspection_shows_the_reason_and_retry_fetches_again(cx: &mut TestAppContext) {
    let transport = FakeTransport::with_response(cx.executor(), 500, "boom");
    transport.push_response(std::time::Duration::ZERO, 200, COUNTRIES);
    let (_workspace, editor, cx) = open_tab(cx, &transport, None);
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        matches!(explorer_state(&editor, cx), ExplorerState::Failed(_)),
        "{:?}",
        explorer_state(&editor, cx)
    );
    assert!(cx.debug_bounds(super::EXPLORER_FETCH_SELECTOR).is_some());
    let events = record_events(&editor, cx);

    click(cx, super::EXPLORER_FETCH_SELECTOR);

    assert_eq!(*events.borrow(), vec![super::ExplorerEvent::FetchSchema]);
    assert_eq!(explorer_state(&editor, cx), ExplorerState::Loaded);
}

#[gpui::test]
fn cancel_stops_a_schema_fetch(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(std::time::Duration::from_secs(30), 200, COUNTRIES);
    let (_workspace, editor, cx) = open_tab(cx, &transport, None);
    editor.update_in(cx, |editor, window, cx| editor.fetch_schema(window, cx));
    cx.run_until_parked();
    draw_window(cx);
    assert_eq!(explorer_state(&editor, cx), ExplorerState::Fetching);

    click(cx, super::EXPLORER_CANCEL_SELECTOR);

    assert_eq!(explorer_state(&editor, cx), ExplorerState::NoSchema);
    assert!(!editor.read_with(cx, |editor, _| editor.is_fetching_schema()));
}

#[gpui::test]
fn the_header_button_hides_and_the_strip_shows_the_explorer(cx: &mut TestAppContext) {
    let (editor, cx) = open_with_schema(cx);
    let wide = cx
        .debug_bounds(super::EXPLORER_SELECTOR)
        .expect("the Explorer is drawn");

    click(cx, super::EXPLORER_TOGGLE_SELECTOR);
    let narrow = cx
        .debug_bounds(super::EXPLORER_SELECTOR)
        .expect("the strip is drawn");
    assert!(editor.read_with(cx, |editor, cx| editor.explorer().read(cx).is_collapsed()));
    assert!(narrow.size.width < wide.size.width / 4.);

    click(cx, super::EXPLORER_TOGGLE_SELECTOR);
    assert!(!editor.read_with(cx, |editor, cx| editor.explorer().read(cx).is_collapsed()));
}
