//! The accessibility checklist pass over the surfaces (`ux-checklist.md`).
//!
//! Two halves, because the test platform never activates GPUI's accessibility tree
//! (`Window::debug_a11y_tree_json` stays `None` without a platform adapter):
//!
//! - **Keyboard reachability and focus return** run live: each editor opens in a real
//!   workspace, Tab walks its tab stops (more than one, all inside the editor, never
//!   stuck), and Shift-Tab returns to the stop Tab came from.
//! - **Accessible labels** are audited in the surfaces' source: every element chain that
//!   takes focus, declares an accessibility role, or is a raw clickable element (an
//!   `.id(…)` + `.on_click(…)` div rather than a `Button`/`IconButton`, which label
//!   themselves) must carry an `.aria_label(…)` in the same chain.
//!
//! What a screen reader actually announces still needs a human (VoiceOver / Orca).

use std::collections::BTreeMap;

use api_model::{
    Auth, Body, DescriptorSource, GraphQlRequest, GrpcRequest, HttpRequest, ItemId, Method,
    OAuth1Auth, SocketIoRequest, WebSocketRequest,
};
use gpui::{
    AppContext as _, Entity, FocusHandle, Focusable, Modifiers, Render, TestAppContext,
    VisualTestContext,
};
use request_editor::RequestEditor;
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::grpc_editor::GrpcEditor;
use request_editor::socketio_editor::SocketIoEditor;
use request_editor::websocket_editor::WebSocketEditor;
use ui::test_support::{draw_window, init_test};
use workspace::{Item, Workspace};

/// The surface sources whose interactive chains must be labelled, keyed by the feature
/// that built them.
const AUDITED_SOURCES: &[(&str, &str)] = &[
    ("git panel", include_str!("../../git/src/panel.rs")),
    ("git changes", include_str!("../../git/src/changes.rs")),
    (
        "git branch picker",
        include_str!("../../git/src/branch_picker.rs"),
    ),
    ("git diff view", include_str!("../../git/src/diff_view.rs")),
    ("git item diff", include_str!("../../git/src/item_diff.rs")),
    (
        "git status item",
        include_str!("../../git/src/status_item.rs"),
    ),
    (
        "HAR export dialog",
        include_str!("../../console/src/har_export_dialog.rs"),
    ),
    (
        "OAuth 1.0 form",
        include_str!("../../request_editor/src/auth_oauth1_form.rs"),
    ),
    (
        "WebSocket settings tab",
        include_str!("../../request_editor/src/websocket_settings_tab.rs"),
    ),
    (
        "SSE raw view",
        include_str!("../../response_viewer/src/sse_raw_view.rs"),
    ),
    (
        "SSE settings",
        include_str!("../../request_editor/src/sse_settings.rs"),
    ),
    (
        "GraphQL explorer",
        include_str!("../../request_editor/src/graphql_explorer.rs"),
    ),
    (
        "GraphQL subscription",
        include_str!("../../request_editor/src/graphql_subscription.rs"),
    ),
    (
        "gRPC transport",
        include_str!("../../request_editor/src/grpc_transport.rs"),
    ),
    (
        "gRPC definition panel",
        include_str!("../../request_editor/src/grpc_definition.rs"),
    ),
    (
        "Socket.IO version picker",
        include_str!("../../request_editor/src/socketio_version_picker.rs"),
    ),
];

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The builder chain `index` sits in: the run of `.method(…)` lines at its indentation,
/// plus the receiver line just above the run. Nested closures sit deeper and stay out.
fn chain_around(lines: &[&str], index: usize) -> String {
    let indent = lines.get(index).map_or(0, |line| indent_of(line));
    let is_link = |line: &&str| indent_of(line) == indent && line.trim_start().starts_with('.');
    let in_chain = |line: &&str| is_link(line) || indent_of(line) > indent;
    let mut start = index;
    while start > 0 && lines.get(start - 1).is_some_and(in_chain) {
        start -= 1;
    }
    // The receiver (`div()`, `h_flex()`, `row`) opens the chain one line above the run.
    let start = start.saturating_sub(1);
    let mut end = index;
    while lines.get(end + 1).is_some_and(in_chain) {
        end += 1;
    }
    let mut chain = String::new();
    for line in lines.get(start..=end).unwrap_or_default() {
        if indent_of(line) <= indent || line.trim_start().starts_with('.') {
            chain.push_str(line.trim());
            chain.push('\n');
        }
    }
    chain
}

/// Whether the chain extends an element bound earlier (`base.role(…)`, `=> row`): its
/// label is set where that element was built, which the audit checks there.
fn builds_on_a_binding(chain: &str, trigger: &str) -> bool {
    let is_binding = |text: &str| {
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let leading = trigger.split('.').next().unwrap_or_default();
    if is_binding(leading) {
        return true;
    }
    let receiver = chain.lines().next().unwrap_or_default();
    is_binding(receiver.rsplit([' ', '(']).next().unwrap_or_default())
}

/// The element chains in `source` that are interactive or announced but carry no label.
fn unlabelled_chains(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut missing = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let triggers = trimmed.starts_with(".track_focus(")
            || trimmed.contains(".role(Role::")
            || trimmed.starts_with(".on_click(");
        if !triggers || trimmed.starts_with("//") {
            continue;
        }
        let chain = chain_around(&lines, index);
        if builds_on_a_binding(&chain, trimmed) {
            continue;
        }
        let own_lines: Vec<&str> = chain.lines().collect();
        let is_raw_click = trimmed.starts_with(".on_click(")
            && own_lines.iter().any(|link| link.starts_with(".id("));
        let needs_label = !trimmed.starts_with(".on_click(") || is_raw_click;
        // A click that only stops propagation (popover chrome) is not a control.
        let inert = trimmed.contains("stop_propagation()");
        if needs_label && !inert && !chain.contains(".aria_label(") {
            missing.push(format!("line {}: {}", index + 1, trimmed));
        }
    }
    missing
}

/// Tab through the tab stops reachable from `start` while focus stays inside `editor`,
/// asserting Shift-Tab returns to the stop each Tab came from. Returns the distinct stops.
fn walk_tab_stops<V: Render + Focusable>(
    name: &str,
    editor: &Entity<V>,
    cx: &mut VisualTestContext,
) -> Vec<FocusHandle> {
    let start = cx.read(|cx| editor.read(cx).focus_handle(cx));
    cx.update(|window, cx| window.focus(&start, cx));
    draw_window(cx);
    let mut stops: Vec<FocusHandle> = Vec::new();
    for _ in 0..64 {
        let (focused, inside) = cx.update(|window, cx| {
            let inside = editor
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx);
            (window.focused(cx), inside)
        });
        let Some(focused) = focused else {
            panic!(
                "{name}: Tab dropped focus entirely after {} stops",
                stops.len()
            );
        };
        if !inside || stops.contains(&focused) {
            break;
        }
        stops.push(focused.clone());
        cx.update(|window, cx| window.focus_next(cx));
        draw_window(cx);
        let advanced = cx.update(|window, cx| window.focused(cx));
        if advanced.as_ref() == Some(&focused) {
            break;
        }
        // Focus return: Shift-Tab undoes the Tab just taken.
        cx.update(|window, cx| window.focus_prev(cx));
        draw_window(cx);
        let returned = cx.update(|window, cx| window.focused(cx));
        assert_eq!(
            returned,
            Some(focused),
            "{name}: Shift-Tab after Tab must return to the stop Tab left"
        );
        cx.update(|window, cx| window.focus_next(cx));
        draw_window(cx);
    }
    stops
}

/// Add `item` to the workspace's center pane, draw it, and walk its tab stops.
fn open_and_walk<T: Item + Render + Focusable>(
    name: &str,
    workspace: &Entity<Workspace>,
    build: impl FnOnce(&mut gpui::Window, &mut gpui::Context<T>) -> T,
    minimum_stops: usize,
    cx: &mut VisualTestContext,
) -> Entity<T> {
    let editor = cx.update(|window, cx| {
        let editor = cx.new(|cx| build(window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx));
        });
        editor
    });
    cx.run_until_parked();
    draw_window(cx);
    let stops = walk_tab_stops(name, &editor, cx);
    assert!(
        stops.len() >= minimum_stops,
        "{name}: Tab reaches {} stops inside the editor, expected at least {minimum_stops}",
        stops.len()
    );
    editor
}

fn click_tab(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("the {selector} tab is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn web_socket_request() -> WebSocketRequest {
    WebSocketRequest {
        id: ItemId::new(),
        name: String::from("Echo"),
        url: String::from("wss://echo.example.test/ws"),
        headers: Vec::new(),
        params: Vec::new(),
        subprotocols: Vec::new(),
        auth: Auth::None,
        settings: None,
        saved_messages: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn socket_io_request() -> SocketIoRequest {
    SocketIoRequest {
        id: ItemId::new(),
        name: String::from("Chat"),
        url: String::from("http://socketio.example.test"),
        path: String::from("/socket.io"),
        namespace: String::from("/"),
        headers: Vec::new(),
        auth_payload: String::new(),
        handshake_timeout_ms: None,
        listen: Vec::new(),
        all_events: true,
        saved_emits: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn grpc_request() -> GrpcRequest {
    GrpcRequest {
        id: ItemId::new(),
        name: String::from("Greeter"),
        target: String::from("grpc.example.test:443"),
        service: String::new(),
        method: String::new(),
        message: String::new(),
        metadata: Vec::new(),
        auth: Auth::None,
        deadline_ms: None,
        tls: true,
        // Proto files, not reflection: the descriptors load without a network call.
        descriptor_source: DescriptorSource::ProtoFiles {
            files: Vec::new(),
            import_paths: Vec::new(),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    }
}

fn graphql_request() -> GraphQlRequest {
    GraphQlRequest {
        id: ItemId::new(),
        name: String::from("Ticks"),
        url: String::from("https://graphql.example.test/graphql"),
        headers: Vec::new(),
        auth: Auth::None,
        query: String::from("subscription {\n  ticks\n}"),
        variables: String::new(),
        operation_name: None,
        settings: None,
        extra: BTreeMap::new(),
    }
}

fn oauth1_request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: String::from("Statuses"),
        method: Method::Get,
        url: String::from("https://api.example.test/v1/statuses"),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::default(),
        auth: Auth::OAuth1(OAuth1Auth::default()),
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Named after the file so the `a11y_editors` test filter selects this proof.
mod a11y_editors {
    use super::*;

    #[gpui::test]
    fn m7_surfaces_are_keyboard_reachable_and_labelled(cx: &mut TestAppContext) {
        let unlabelled: Vec<String> = AUDITED_SOURCES
            .iter()
            .flat_map(|(surface, source)| {
                unlabelled_chains(source)
                    .into_iter()
                    .map(move |chain| format!("{surface}: {chain}"))
            })
            .collect();
        assert!(
            unlabelled.is_empty(),
            "every focusable, role-bearing or raw clickable element has an accessible label:\n{}",
            unlabelled.join("\n")
        );

        cx.update(|cx| {
            init_test(cx);
            text_input::init(cx);
            request_editor::init(cx);
            console::init(cx);
            let problems = pustman_actions::load_default_keymap(cx);
            assert!(problems.is_empty(), "{problems:?}");
        });
        let (workspace, cx) = cx.add_window_view(Workspace::new);
        cx.update(|window, _cx| window.activate_window());
        draw_window(cx);

        // The OAuth 1.0 form in the HTTP editor's Auth tab.
        let editor = open_and_walk(
            "HTTP editor, OAuth 1.0 auth",
            &workspace,
            |window, cx| RequestEditor::new(oauth1_request(), window, cx),
            2,
            cx,
        );
        click_tab("request-tab-auth", cx);
        let auth_editor_stops = walk_tab_stops("OAuth 1.0 Auth tab", &editor, cx);
        // Signature method, consumer key/secret, token/secret, and the Add-to picker at least.
        assert!(
            auth_editor_stops.len() >= 6,
            "OAuth 1.0 Auth tab: Tab reaches {} stops, expected the form's fields",
            auth_editor_stops.len()
        );

        // The WebSocket Settings tab.
        let settings_editor = open_and_walk(
            "WebSocket editor",
            &workspace,
            |window, cx| WebSocketEditor::new(web_socket_request(), window, cx),
            2,
            cx,
        );
        click_tab("websocket-tab-settings", cx);
        let settings_stops = walk_tab_stops("WebSocket Settings tab", &settings_editor, cx);
        assert!(
            settings_stops.len() >= 3,
            "WebSocket Settings tab: Tab reaches {} stops, expected its setting fields",
            settings_stops.len()
        );

        // The Socket.IO editor with its version picker.
        open_and_walk(
            "Socket.IO editor",
            &workspace,
            |window, cx| SocketIoEditor::new(socket_io_request(), window, cx),
            2,
            cx,
        );

        // The gRPC editor with its transport choice.
        open_and_walk(
            "gRPC editor",
            &workspace,
            |window, cx| GrpcEditor::new(grpc_request(), window, cx),
            2,
            cx,
        );

        // The GraphQL editor (schema bar, explorer, Subscribe).
        open_and_walk(
            "GraphQL editor",
            &workspace,
            |window, cx| GraphQlEditor::new(graphql_request(), window, cx),
            2,
            cx,
        );
    }
}
