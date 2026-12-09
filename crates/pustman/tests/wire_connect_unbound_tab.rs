//! Connecting a tab the scope wire left unbound (human report "still UNABLE TO
//! SELECT ENV VAR"): a request tab saved by an older build comes back with a bare
//! draft — no workspace key — so with `pustman_workspace` open it stays unbound, and its
//! Bearer token's `{{gh_api_key}}` read "not defined in any scope" while the `{}` picker
//! offered only "New secret variable…", which created variables the tab could never
//! resolve.
//!
//! Now such a tab shows a notice naming the workspace with a "Connect to …" action, its
//! picker starts with the same Connect, and its variable line says the tab isn't
//! connected. Connecting — from the notice, the picker, "Set it…" or "New secret
//! variable…" — binds it as a fresh tab binds: scopes, keychain, installation key and
//! restore key, so it stays bound after a relaunch. Nothing binds without the click, and
//! a History tab recorded in another folder is offered a Connect naming why it is unbound.
//!
//! Every Connect goes through one confirm dialog naming the workspace, the
//! host and the draft's risky settings — Cancel and Escape bind nothing, Enter connects;
//! a History tab restored unbound stays unconnectable after a relaunch; and a
//! Connect captured for one folder binds nothing once another has opened.
//!
//! The app boots through the real `pustman::init_with_store` over one in-memory store
//! shared by every launch; the OS keychain is a `MemorySecretStore` and the sends go to a
//! `FakeTransport` (the `wire_untitled_tab_scopes` shape). Every value is obviously fake.

#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_model::{Auth, Body, HttpRequest, ItemId, Method};
use environment_picker::env_editor::{EnvEditor, Open as OpenEnvEditor, Save as SaveVariables};
use environment_picker::secret_values::{self, SecretInputs};
use gpui::{Action, AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use http_engine::{FakeTransport, HttpClient, ResolvedRequest};
use pustman::{StartupProblems, StoreLocation, WORKSPACE_ID};
use pustman_actions::workspace::NewGraphQlRequest;
use request_editor::connect_confirm::{
    CONNECT_CONFIRM_CANCEL_SELECTOR, CONNECT_CONFIRM_CONNECT_SELECTOR, ConnectConfirm,
};
use request_editor::graphql_editor::GraphQlEditor;
use request_editor::send::set_http_client;
use request_editor::variable_line::EntryState;
use request_editor::workspace_connect::{
    KeptUnbound, NOTHING_CONNECTED_MESSAGE, WORKSPACE_CONNECT_NOTICE_SELECTOR, WorkspaceConnect,
};
use request_editor::{HistoryOrigin, RequestEditor};
use secrets::{MemorySecretStore, SecretStore};
use storage::{LocalStore, OpenTab};
use ui::components::banner::{banner_action_selector, banner_message_selector};
use ui::components::toast::toast_message_selector;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};

/// The obviously fake secret the save writes (`.agents/rules/tests.md`).
const FAKE_SECRET: &str = "token-REDACTED-example";

/// Where the legacy tab sends: a literal host, nothing from the workspace.
const TARGET: &str = "https://api.example.test/user";

/// The workspace's name, as the notice names it.
const WORKSPACE_NAME: &str = "pustman_workspace";

/// The variable the legacy tab's Bearer token uses.
const TOKEN_VARIABLE: &str = "gh_api_key";

/// The notice an unbound tab shows while `pustman_workspace` is open.
const NOTICE: &str =
    "This tab isn't connected to pustman_workspace, so it can't use its variables or secrets.";

/// The picker's first entry on such a tab.
const PICKER_CONNECT: &str = "Connect to pustman_workspace to use its variables";

/// "New secret variable…" on such a tab.
const NEW_SECRET_CONNECT: &str = "Connect to pustman_workspace and add a secret variable…";

/// The connect confirm's heading and message for the legacy tab.
const CONFIRM_TITLE: &str = "Connect this tab to pustman_workspace?";
const CONFIRM_MESSAGE: &str =
    "Its variables and secrets, including keychain values, will be sent to api.example.test.";

/// The variable line's reason for an undefined name on such a tab.
const NOT_CONNECTED: &str = "can't be resolved: this tab isn't connected to pustman_workspace.";

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
}

/// The human's `pustman_workspace`: no globals, no environments, no collections yet.
fn empty_workspace() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": WORKSPACE_NAME,
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    Fixture {
        _directory: directory,
        root,
    }
}

fn shared_store() -> Arc<Mutex<LocalStore>> {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    Arc::new(Mutex::new(store))
}

/// The human's tab: an unsaved request with a literal URL and a Bearer token naming a
/// variable.
fn legacy_request() -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "Untitled GraphQL Request".to_string(),
        method: Method::Get,
        url: TARGET.to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::Bearer {
            token: Some(format!("{{{{{TOKEN_VARIABLE}}}}}")),
            extra: BTreeMap::new(),
        },
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Save `request` as an older build saved an open tab: the bare request document,
/// with no workspace key beside it.
fn seed_legacy_tab(store: &Arc<Mutex<LocalStore>>, request: &HttpRequest) {
    let store = store.lock().expect("the store is not poisoned");
    store
        .open_tabs()
        .insert(&OpenTab {
            workspace_id: WORKSPACE_ID.to_string(),
            position: 0,
            item_id: request.id.to_string(),
            pinned: false,
            draft_json: Some(serde_json::to_value(request).expect("the request serializes")),
        })
        .expect("the legacy tab is saved");
}

/// Boot the app over `store` with `keychain` and a fake transport; its saved tabs come
/// back. `fixture`'s folder opens when given.
fn launch<'a>(
    cx: &'a mut TestAppContext,
    store: &Arc<Mutex<LocalStore>>,
    fixture: Option<&Fixture>,
    keychain: Arc<MemorySecretStore>,
) -> (Entity<Workspace>, FakeTransport, &'a mut VisualTestContext) {
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(Arc::clone(store))));
    let transport = FakeTransport::new(cx.executor());
    for _ in 0..2 {
        transport.push_response(Duration::ZERO, 200, b"ok".to_vec());
    }
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(|cx| set_http_client(client, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|_window, cx| StartupProblems::attach_workspace(&workspace, cx));
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    let keychain: Arc<dyn SecretStore> = keychain;
    cx.update(|_window, cx| secret_values::install_inputs(cx, SecretInputs { store: keychain }));
    if let Some(fixture) = fixture {
        open_folder(&workspace, fixture, cx);
    }
    draw_window(cx);
    (workspace, transport, cx)
}

fn open_folder(workspace: &Entity<Workspace>, fixture: &Fixture, cx: &mut VisualTestContext) {
    let opened = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = fixture.root.clone();
    cx.update(|_, cx| opened.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

/// The first open tab of kind `T`, made the active one.
fn activate<T: 'static>(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<T> {
    let pane = cx.read(|cx| workspace.read(cx).center_pane().clone());
    let found = cx.read(|cx| {
        pane.read(cx).items().enumerate().find_map(|(index, item)| {
            item.to_any_view()
                .downcast::<T>()
                .ok()
                .map(|editor| (index, editor))
        })
    });
    let (index, editor) = found.expect("a tab of the expected kind is open");
    cx.update(|_, cx| pane.update(cx, |pane, cx| pane.set_active_index(index, cx)));
    cx.run_until_parked();
    draw_window(cx);
    editor
}

/// The active tab as `T`, when it is one.
fn active_tab<T: 'static>(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<T>> {
    cx.read(|cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .center_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.to_any_view().downcast::<T>().ok())
        })
    })
}

/// Fill the open variables editor's last row and press Save.
fn fill_and_save(
    variables: &Entity<EnvEditor>,
    cx: &mut VisualTestContext,
    secret: bool,
    value: &str,
) {
    let row_id = cx
        .read(|cx| variables.read(cx).row_ids())
        .last()
        .cloned()
        .expect("the added row");
    let fields = cx
        .read(|cx| variables.read(cx).row_fields(&row_id))
        .expect("the added row's fields");
    let field = if secret { fields.secret } else { fields.shared }
        .expect("the added row has the value field its kind keeps");
    cx.update(|_, cx| field.update(cx, |field, cx| field.set_text(value, cx)));
    cx.update(|window, cx| window.dispatch_action(SaveVariables.boxed_clone(), cx));
    cx.run_until_parked();
    draw_window(cx);
}

/// Save one globals variable through the variables editor's real save path.
fn save_global(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    name: &str,
    secret: bool,
    value: &str,
) {
    cx.dispatch_action(OpenEnvEditor {
        add: Some(name.to_string()),
        secret,
        ticket: None,
    });
    cx.run_until_parked();
    draw_window(cx);
    let variables = active_tab::<EnvEditor>(workspace, cx).expect("the variables editor opens");
    fill_and_save(&variables, cx, secret, value);
}

/// Let the autosave tick (2 s) save every open tab's draft.
fn autosave(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
}

fn selector(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

fn choices(editor: &Entity<RequestEditor>, cx: &VisualTestContext) -> Vec<(String, bool)> {
    cx.read(|cx| editor.read(cx).auth_tab().read(cx).variable_choices())
        .into_iter()
        .map(|choice| (choice.name, choice.secret))
        .collect()
}

fn line_state(editor: &Entity<RequestEditor>, cx: &VisualTestContext, name: &str) -> EntryState {
    cx.read(|cx| {
        editor
            .read(cx)
            .variable_line()
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.state.clone())
            .unwrap_or_else(|| panic!("{name} is on the variable line"))
    })
}

fn authorization(request: &ResolvedRequest) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("authorization"))
        .map(|header| header.value.as_str())
}

fn send(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.start_send(cx)));
    cx.run_until_parked();
    draw_window(cx);
}

/// The connect confirm, while it is open.
fn confirm_dialog(
    workspace: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<ConnectConfirm>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .modal_layer()
            .active_modal::<ConnectConfirm>()
    })
}

/// The notice is on screen with its Connect action.
fn assert_offers_connect(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    assert!(
        matches!(
            cx.read(|cx| editor.read(cx).workspace_connect().clone()),
            WorkspaceConnect::Offer { ref workspace, .. } if workspace == WORKSPACE_NAME
        ),
        "the unbound tab is offered a connection to the open workspace"
    );
    assert!(cx.debug_bounds(WORKSPACE_CONNECT_NOTICE_SELECTOR).is_some());
    assert!(
        cx.debug_bounds(selector(banner_message_selector(NOTICE)))
            .is_some(),
        "the notice says why the tab resolves nothing"
    );
    assert!(
        cx.debug_bounds(selector(banner_action_selector(NOTICE)))
            .is_some(),
        "the notice offers Connect"
    );
}

/// The reproduction, end to end over three launches: the legacy tab is offered Connect
/// in its picker and notice, and once connected lists the Secret global, resolves it on
/// the variable line, sends its keychain value, and is still bound after a relaunch.
#[gpui::test]
fn wire_legacy_tab_connects_lists_resolves_sends_and_stays_bound(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
    third: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let request = legacy_request();
    seed_legacy_tab(&store, &request);

    // Launch one: the legacy tab comes back unbound; the secret is saved meanwhile.
    {
        let (workspace, _transport, cx) =
            launch(first, &store, Some(&fixture), Arc::clone(&keychain));
        save_global(&workspace, cx, TOKEN_VARIABLE, true, FAKE_SECRET);
        let editor = activate::<RequestEditor>(&workspace, cx);
        assert_eq!(cx.read(|cx| editor.read(cx).draft().id), request.id);
        assert_offers_connect(&editor, cx);
        assert_eq!(choices(&editor, cx), Vec::new(), "nothing binds on its own");
        autosave(cx);
    }

    // Launch two: still unbound; Connect from the picker.
    {
        let (workspace, transport, cx) =
            launch(second, &store, Some(&fixture), Arc::clone(&keychain));
        let editor = activate::<RequestEditor>(&workspace, cx);
        assert_offers_connect(&editor, cx);
        assert_eq!(
            line_state(&editor, cx, TOKEN_VARIABLE),
            EntryState::Unresolved {
                message: NOT_CONNECTED.to_string(),
                fix: request_editor::variable_line::VariableFix::OpenVariablesEditor,
            },
            "the variable line gives the real reason"
        );
        click(cx, "request-tab-auth");
        click(cx, "auth-use-variable-token");
        let connect = cx
            .debug_bounds(PICKER_CONNECT)
            .expect("the picker offers Connect");
        let new_secret = cx
            .debug_bounds(NEW_SECRET_CONNECT)
            .expect("the picker still offers a new secret");
        assert!(
            connect.origin.y < new_secret.origin.y,
            "Connect is the picker's first entry"
        );

        click(cx, PICKER_CONNECT);
        let dialog = confirm_dialog(&workspace, cx).expect("Connect asks first");
        assert_eq!(cx.read(|cx| dialog.read(cx).title()), CONFIRM_TITLE);
        assert_eq!(cx.read(|cx| dialog.read(cx).message()), CONFIRM_MESSAGE);
        assert!(cx.read(|cx| dialog.read(cx).warnings().is_empty()));
        assert!(
            cx.read(|cx| editor.read(cx).installation_key().is_none()),
            "nothing binds before the user confirms"
        );
        click(cx, CONNECT_CONFIRM_CONNECT_SELECTOR);

        assert!(
            cx.debug_bounds(TOKEN_VARIABLE).is_some(),
            "the picker reopens listing the workspace's secret global"
        );
        assert_eq!(
            choices(&editor, cx),
            vec![(TOKEN_VARIABLE.to_string(), true)],
            "the connected tab offers the secret global, as a Secret"
        );
        assert_eq!(
            cx.read(|cx| editor.read(cx).workspace_connect().clone()),
            WorkspaceConnect::None,
            "a connected tab shows no notice"
        );
        assert!(cx.debug_bounds(WORKSPACE_CONNECT_NOTICE_SELECTOR).is_none());
        assert!(
            matches!(
                line_state(&editor, cx, TOKEN_VARIABLE),
                EntryState::Resolved { secret: true, .. }
            ),
            "the variable line resolves the secret, masked"
        );
        send(&editor, cx);
        let sent: Vec<Option<String>> = transport
            .requests()
            .iter()
            .map(|request| authorization(request).map(str::to_string))
            .collect();
        assert_eq!(
            sent,
            vec![Some(format!("Bearer {FAKE_SECRET}"))],
            "the send carries the keychain value"
        );
        assert!(
            cx.read(|cx| editor.read(cx).restore_binding().is_some()),
            "the connected tab remembers its workspace for the next launch"
        );
        autosave(cx);
    }

    // Launch three: the tab comes back bound, with no notice and no click.
    let (workspace, transport, cx) = launch(third, &store, Some(&fixture), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);
    assert_eq!(cx.read(|cx| editor.read(cx).draft().id), request.id);
    assert_eq!(
        cx.read(|cx| editor.read(cx).workspace_connect().clone()),
        WorkspaceConnect::None,
        "the relaunched tab is bound: nothing to connect"
    );
    assert_eq!(
        choices(&editor, cx),
        vec![(TOKEN_VARIABLE.to_string(), true)]
    );
    send(&editor, cx);
    let sent: Vec<Option<String>> = transport
        .requests()
        .iter()
        .map(|request| authorization(request).map(str::to_string))
        .collect();
    assert_eq!(sent, vec![Some(format!("Bearer {FAKE_SECRET}"))]);
}

/// Without the click nothing binds: a global saved while the legacy tab is open never
/// reaches it, its sends record no workspace and it remembers none.
#[gpui::test]
fn wire_legacy_tab_never_binds_without_connect(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    save_global(&workspace, cx, TOKEN_VARIABLE, true, FAKE_SECRET);
    save_global(&workspace, cx, "page_size", false, "20");
    let editor = activate::<RequestEditor>(&workspace, cx);

    assert_offers_connect(&editor, cx);
    assert_eq!(choices(&editor, cx), Vec::new());
    assert_eq!(
        cx.read(|cx| editor.read(cx).installation_key().map(str::to_string)),
        None
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).restore_binding().map(str::to_string)),
        None
    );
    assert!(matches!(
        line_state(&editor, cx, TOKEN_VARIABLE),
        EntryState::Unresolved { .. }
    ));
}

/// "Set it…" on the legacy tab connects it first: the secret it defines lands in the
/// workspace the tab is now bound to, and resolves there.
#[gpui::test]
fn wire_set_it_on_a_legacy_tab_connects_then_defines_the_secret(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);

    click(cx, selector(format!("variable-fix-{TOKEN_VARIABLE}")));
    click(cx, CONNECT_CONFIRM_CONNECT_SELECTOR);

    assert!(
        cx.read(|cx| editor.read(cx).installation_key().is_some()),
        "Set it… connected the tab"
    );
    let variables =
        active_tab::<EnvEditor>(&workspace, cx).expect("then the variables editor opens");
    fill_and_save(&variables, cx, true, FAKE_SECRET);
    assert!(matches!(
        line_state(&editor, cx, TOKEN_VARIABLE),
        EntryState::Resolved { secret: true, .. }
    ));
}

/// "New secret variable…" on the legacy tab connects it, then binds the Token field to
/// the variable it creates, which resolves in that tab.
#[gpui::test]
fn wire_new_secret_variable_on_a_legacy_tab_connects_and_resolves(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);
    click(cx, "request-tab-auth");
    click(cx, "auth-use-variable-token");

    assert!(
        cx.debug_bounds("New secret variable…").is_none(),
        "the entry says it connects"
    );
    click(cx, NEW_SECRET_CONNECT);
    click(cx, CONNECT_CONFIRM_CONNECT_SELECTOR);

    assert!(
        cx.read(|cx| editor.read(cx).installation_key().is_some()),
        "New secret variable… connected the tab"
    );
    let variables =
        active_tab::<EnvEditor>(&workspace, cx).expect("then the variables editor opens");
    cx.simulate_input("my_token");
    fill_and_save(&variables, cx, true, FAKE_SECRET);
    let token = cx.read(|cx| {
        editor
            .read(cx)
            .auth_tab()
            .read(cx)
            .bearer_token_input()
            .read(cx)
            .text()
    });
    assert_eq!(
        token, "{{my_token}}",
        "the field is bound to the new variable"
    );
    assert!(matches!(
        line_state(&editor, cx, "my_token"),
        EntryState::Resolved { secret: true, .. }
    ));
    send(&editor, cx);
    let sent: Vec<Option<String>> = transport
        .requests()
        .iter()
        .map(|request| authorization(request).map(str::to_string))
        .collect();
    assert_eq!(sent, vec![Some(format!("Bearer {FAKE_SECRET}"))]);
}

/// A History tab recorded in another folder stays unbound until the user connects it:
/// its notice says why and offers a Connect, and so does its picker.
#[gpui::test]
fn wire_history_tab_from_another_folder_is_offered_connect(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    save_global(&workspace, cx, TOKEN_VARIABLE, true, FAKE_SECRET);
    let origin = HistoryOrigin {
        installation_key: "another-folder.0123456789abcdef0123456789abcdef".to_string(),
        recorded_id: ItemId::new(),
    };
    let editor = cx.update(|window, cx| {
        cx.new(|cx| RequestEditor::from_history(legacy_request(), origin, window, cx))
    });
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor.clone(), cx))
        })
    });
    cx.run_until_parked();
    let editor = activate::<RequestEditor>(&workspace, cx);

    let state = cx.read(|cx| editor.read(cx).workspace_connect().clone());
    let (WorkspaceConnect::Offer { .. }, Some(reason)) = (&state, state.notice()) else {
        panic!("a History tab from another folder is told why and offered Connect: {state:?}");
    };
    assert_eq!(
        reason,
        "This tab was opened from History recorded in another workspace folder, so it can't use pustman_workspace's variables or secrets."
    );
    assert!(
        cx.debug_bounds(selector(banner_message_selector(&reason)))
            .is_some(),
        "the notice says why"
    );
    assert!(
        cx.debug_bounds(selector(banner_action_selector(&reason)))
            .is_some(),
        "the notice offers a Connect"
    );
    click(cx, "request-tab-auth");
    click(cx, "auth-use-variable-token");
    assert!(
        cx.debug_bounds(PICKER_CONNECT).is_some(),
        "the picker offers a Connect"
    );
    assert_eq!(choices(&editor, cx), Vec::new());
    assert_eq!(
        cx.read(|cx| editor.read(cx).installation_key().map(str::to_string)),
        None
    );
}

/// A GraphQL tab filled in before any folder opened is unbound too: its notice's Connect
/// binds it, and its picker then lists the workspace's globals.
#[gpui::test]
fn wire_unbound_graphql_tab_connects_from_its_notice(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = launch(cx, &store, None, Arc::clone(&keychain));
    cx.dispatch_action(NewGraphQlRequest);
    cx.run_until_parked();
    cx.simulate_input("https://api.example.test/graphql");
    cx.run_until_parked();
    open_folder(&workspace, &fixture, cx);
    save_global(&workspace, cx, "page_size", false, "20");
    let editor = activate::<GraphQlEditor>(&workspace, cx);
    assert!(cx.read(|cx| editor.read(cx).workspace_connect().is_offer()));
    assert!(
        cx.debug_bounds(selector(banner_message_selector(NOTICE)))
            .is_some()
    );

    click(cx, selector(banner_action_selector(NOTICE)));
    click(cx, CONNECT_CONFIRM_CONNECT_SELECTOR);

    assert_eq!(
        cx.read(|cx| editor.read(cx).workspace_connect().clone()),
        WorkspaceConnect::None
    );
    assert!(cx.read(|cx| editor.read(cx).installation_key().is_some()));
    let listed: Vec<String> = cx
        .read(|cx| editor.read(cx).auth_tab().read(cx).variable_choices())
        .into_iter()
        .map(|choice| choice.name)
        .collect();
    assert_eq!(listed, vec!["page_size".to_string()]);
}

/// Add `editor` to the window's center pane and make it the active tab.
fn add_tab(
    workspace: &Entity<Workspace>,
    editor: Entity<RequestEditor>,
    cx: &mut VisualTestContext,
) {
    cx.update(|_, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace
                .center_pane()
                .update(cx, |pane, cx| pane.add_tab_item(editor, cx))
        })
    });
    cx.run_until_parked();
    draw_window(cx);
}

/// The tab is told why it stays unbound — opened from History — and offered no Connect
/// anywhere: not in its notice, not in its picker.
fn assert_kept_unbound_as_history(editor: &Entity<RequestEditor>, cx: &mut VisualTestContext) {
    let state = cx.read(|cx| editor.read(cx).workspace_connect().clone());
    assert_eq!(
        state.kept_unbound(),
        Some(KeptUnbound::History),
        "{state:?}"
    );
    let reason = state.notice().expect("the notice says why");
    assert!(
        cx.debug_bounds(selector(banner_message_selector(&reason)))
            .is_some()
    );
    assert!(
        cx.debug_bounds(selector(banner_action_selector(&reason)))
            .is_none(),
        "the notice offers no Connect"
    );
    click(cx, "request-tab-auth");
    click(cx, "auth-use-variable-token");
    assert!(cx.debug_bounds(PICKER_CONNECT).is_none());
    assert!(cx.debug_bounds(NEW_SECRET_CONNECT).is_none());
    assert_eq!(choices(editor, cx), Vec::new());
    assert_eq!(
        cx.read(|cx| editor.read(cx).installation_key().map(str::to_string)),
        None
    );
}

/// A History row that recorded no folder opens a tab the wire binds to the open folder
/// on its own: every row was recorded locally and its URL shows before Send, so it is
/// bound in full with no Connect offer.
#[gpui::test]
fn wire_keyless_history_row_is_bound_not_offered_connect(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    save_global(&workspace, cx, TOKEN_VARIABLE, true, FAKE_SECRET);
    let editor = cx.update(|window, cx| {
        cx.new(|cx| RequestEditor::from_unkeyed_history(legacy_request(), window, cx))
    });
    add_tab(&workspace, editor, cx);
    let editor = activate::<RequestEditor>(&workspace, cx);

    let state = cx.read(|cx| editor.read(cx).workspace_connect().clone());
    assert!(!state.is_offer(), "{state:?}");
    assert_eq!(state.notice(), None);
    assert_eq!(
        choices(&editor, cx),
        vec![(TOKEN_VARIABLE.to_string(), true)]
    );
    assert!(
        cx.read(|cx| editor.read(cx).installation_key().is_some()),
        "the tab is bound to the open folder"
    );
}

/// A History tab recorded in another folder comes back after a relaunch — as a restored
/// tab, with no History row behind it — still never offered a Connect.
#[gpui::test]
fn wire_history_tab_from_another_folder_stays_unconnectable_after_a_relaunch(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let request = legacy_request();
    {
        let (workspace, _transport, cx) =
            launch(first, &store, Some(&fixture), Arc::clone(&keychain));
        let origin = HistoryOrigin {
            installation_key: "another-folder.0123456789abcdef0123456789abcdef".to_string(),
            recorded_id: ItemId::new(),
        };
        let editor = cx.update(|window, cx| {
            cx.new(|cx| RequestEditor::from_history(request.clone(), origin, window, cx))
        });
        add_tab(&workspace, editor, cx);
        autosave(cx);
    }

    let (workspace, _transport, cx) = launch(second, &store, Some(&fixture), Arc::clone(&keychain));
    save_global(&workspace, cx, TOKEN_VARIABLE, true, FAKE_SECRET);
    let editor = activate::<RequestEditor>(&workspace, cx);
    assert_eq!(
        cx.read(|cx| editor.read(cx).history_origin().cloned()),
        None
    );
    assert_eq!(
        cx.read(|cx| editor.read(cx).kept_unbound()),
        Some(KeptUnbound::History),
        "the reason came back with the draft"
    );
    assert_kept_unbound_as_history(&editor, cx);
}

/// Cancel and Escape bind nothing; Enter in the dialog connects.
#[gpui::test]
fn wire_connect_confirm_cancel_and_escape_bind_nothing_and_enter_connects(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);
    let unbound = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let editor = editor.read(cx);
            editor.installation_key().is_none() && editor.restore_binding().is_none()
        })
    };

    click(cx, selector(banner_action_selector(NOTICE)));
    assert!(confirm_dialog(&workspace, cx).is_some());
    click(cx, CONNECT_CONFIRM_CANCEL_SELECTOR);
    assert!(confirm_dialog(&workspace, cx).is_none());
    assert!(unbound(cx), "Cancel binds nothing");

    click(cx, selector(banner_action_selector(NOTICE)));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(confirm_dialog(&workspace, cx).is_none());
    assert!(unbound(cx), "Escape binds nothing");
    assert!(cx.read(|cx| editor.read(cx).workspace_connect().is_offer()));

    click(cx, selector(banner_action_selector(NOTICE)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    assert!(confirm_dialog(&workspace, cx).is_none());
    assert!(!unbound(cx), "Enter connects");
}

/// The confirm names a templated host for what it is, and every risky setting.
#[gpui::test]
fn wire_connect_confirm_names_a_variable_host_and_risky_settings(cx: &mut TestAppContext) {
    let fixture = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    let request = HttpRequest {
        url: "{{base_url}}/user".to_string(),
        settings: Some(api_model::RequestSettings {
            verify_tls: Some(false),
            keep_authorization: Some(true),
            proxy_bypass: Some(true),
            ..api_model::RequestSettings::default()
        }),
        ..legacy_request()
    };
    seed_legacy_tab(&store, &request);
    let (workspace, _transport, cx) = launch(cx, &store, Some(&fixture), Arc::clone(&keychain));
    activate::<RequestEditor>(&workspace, cx);

    click(cx, selector(banner_action_selector(NOTICE)));

    let dialog = confirm_dialog(&workspace, cx).expect("Connect asks first");
    assert_eq!(
        cx.read(|cx| dialog.read(cx).message()),
        "Its variables and secrets, including keychain values, will be sent to the host {{base_url}} resolves to."
    );
    assert_eq!(
        cx.read(|cx| dialog.read(cx).warnings().to_vec()),
        vec![
            "TLS certificate verification is off for this request.".to_string(),
            "The Authorization header is kept across redirects, which can carry it to another host."
                .to_string(),
            "This request bypasses the configured proxy.".to_string(),
        ]
    );
}

/// A Connect offered while folder A was open binds nothing once folder B has opened:
/// no installation key, no restore key, no scopes.
#[gpui::test]
fn wire_a_connect_offered_for_one_folder_binds_nothing_after_another_opens(
    cx: &mut TestAppContext,
) {
    let first_folder = empty_workspace();
    let second_folder = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, _transport, cx) =
        launch(cx, &store, Some(&first_folder), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);
    let WorkspaceConnect::Offer { connect, .. } =
        cx.read(|cx| editor.read(cx).workspace_connect().clone())
    else {
        panic!("the legacy tab is offered a Connect");
    };

    open_folder(&workspace, &second_folder, cx);
    save_global(
        &workspace,
        cx,
        TOKEN_VARIABLE,
        false,
        "plain-REDACTED-example",
    );
    let bound = cx.update(|_, cx| connect(cx));
    cx.run_until_parked();

    assert!(!bound, "the stale Connect reports that it bound nothing");
    let editor_state = cx.read(|cx| {
        let editor = editor.read(cx);
        (
            editor.installation_key().map(str::to_string),
            editor.restore_binding().map(str::to_string),
        )
    });
    assert_eq!(editor_state, (None, None));
    assert_eq!(choices(&editor, cx), Vec::new(), "no scopes");
}

/// A Connect confirmed after another folder opened binds nothing and says so.
#[gpui::test]
fn wire_a_confirmed_connect_after_the_folder_changed_binds_nothing_and_says_so(
    cx: &mut TestAppContext,
) {
    let first_folder = empty_workspace();
    let second_folder = empty_workspace();
    let store = shared_store();
    let keychain = Arc::new(MemorySecretStore::new());
    seed_legacy_tab(&store, &legacy_request());
    let (workspace, _transport, cx) =
        launch(cx, &store, Some(&first_folder), Arc::clone(&keychain));
    let editor = activate::<RequestEditor>(&workspace, cx);
    click(cx, selector(banner_action_selector(NOTICE)));
    assert!(confirm_dialog(&workspace, cx).is_some());

    open_folder(&workspace, &second_folder, cx);
    if confirm_dialog(&workspace, cx).is_some() {
        click(cx, CONNECT_CONFIRM_CONNECT_SELECTOR);
    } else {
        panic!("the dialog stays up while the folder changes");
    }

    assert_eq!(
        cx.read(|cx| editor.read(cx).installation_key().map(str::to_string)),
        None
    );
    assert!(
        cx.debug_bounds(selector(toast_message_selector(NOTHING_CONNECTED_MESSAGE)))
            .is_some(),
        "the user is told nothing was connected"
    );
}
