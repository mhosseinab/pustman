//! The Git panel wire: in the app as `pustman::init` builds it, `git::TogglePanel`
//! opens the panel over a workspace folder that is a git repository. A request edited in
//! the app is committed by itself — the other changed request left unchecked — and
//! `git log -1` then carries the panel's message and only that request's file.
//!
//! The repository is a temp folder driven by the real `git` CLI (through `smol::process`,
//! AGENTS.md); the panel runs its own real `GitCli` backend.

// This file is a test crate: `clippy.toml` allows `expect` in tests, but clippy only
// recognises `#[test]` fns as such, so the helpers below ask for the same courtesy.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use api_model::{Auth, Collection, HttpRequest, ItemId, Method, Request};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use pustman::StoreLocation;
use pustman_actions::quick_open::Toggle as ToggleQuickOpen;
use storage::LocalStore;
use ui::test_support::draw_window;
use workspace::{Workspace, WorkspaceOpen};
use workspace_store::{Item, ItemBody};

const EDITED_NAME: &str = "Alpha orders";
const OTHER_NAME: &str = "Beta orders";
const MESSAGE: &str = "Point Alpha orders at v2";

/// Run `git` in `root`, returning its stdout; a failing command fails the test.
fn git(root: &Path, args: &[&str]) -> String {
    let output = smol::block_on(
        smol::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output(),
    )
    .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} fails: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn http_request(name: &str) -> Request {
    Request::Http(HttpRequest {
        id: ItemId::new(),
        name: name.to_string(),
        method: Method::Get,
        url: "https://api.example.test/orders".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: api_model::Body::None,
        auth: Auth::Inherit,
        settings: None,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    })
}

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    /// The edited request's file, relative to `root`.
    edited_file: PathBuf,
    /// The other request's item and file, relative to `root`.
    other: Item,
    other_file: PathBuf,
}

/// A committed workspace repository: collection "Orders" holding two requests.
fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    let root = directory.path().to_path_buf();
    let document = serde_json::json!({
        "id": ItemId::new().to_string(),
        "name": "Git panel workspace",
        "format_version": "1.0",
    });
    std::fs::write(
        root.join("pustman.json"),
        serde_json::to_string_pretty(&document).expect("the fixture serializes"),
    )
    .expect("the workspace file is written");
    let edited = http_request(EDITED_NAME);
    let other = http_request(OTHER_NAME);
    let collection = Collection {
        id: ItemId::new(),
        name: "Orders".to_string(),
        description: None,
        auth: Auth::Inherit,
        variables: Vec::new(),
        order: vec![
            edited.id().expect("the request has an id"),
            other.id().expect("the request has an id"),
        ],
        children: Vec::new(),
        extra: BTreeMap::new(),
    };
    let collection_file = workspace_store::save_item(
        &root,
        &Item {
            body: ItemBody::Collection(collection),
            dir: PathBuf::from("collections"),
            path: None,
        },
    )
    .expect("the collection is written");
    let collection_dir = collection_file
        .parent()
        .expect("a collection file lives in its own directory")
        .to_path_buf();
    let save_request = |request: Request| {
        let mut item = Item {
            body: ItemBody::Request(request),
            dir: collection_dir.clone(),
            path: None,
        };
        let file = workspace_store::save_item(&root, &item).expect("the request is written");
        item.path = Some(file.clone());
        (item, file)
    };
    let (_, edited_file) = save_request(edited);
    let (other, other_file) = save_request(other);

    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    git(&root, &["config", "user.name", "Pustman Test"]);
    git(&root, &["config", "user.email", "test@example.test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["add", "--all"]);
    git(&root, &["commit", "--quiet", "-m", "Initial workspace"]);
    Fixture {
        _directory: directory,
        root,
        edited_file,
        other,
        other_file,
    }
}

fn boot(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let mut store = LocalStore::open_in_memory().expect("the in-memory store opens");
    store.migrate().expect("the schema migrates");
    let store = Arc::new(Mutex::new(store));
    cx.update(|cx| pustman::init_with_store(cx, StoreLocation::Shared(store)));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, _cx| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

fn open_folder(cx: &mut VisualTestContext, workspace: &Entity<Workspace>, root: &Path) {
    let opener = cx
        .read(|cx| WorkspaceOpen::for_window(workspace.entity_id(), cx))
        .expect("the window has open-workspace state");
    let root = root.to_path_buf();
    cx.update(|_, cx| opener.update(cx, |opener, cx| opener.open_folder(root, cx)));
    cx.run_until_parked();
    draw_window(cx);
}

fn save_keys(cx: &VisualTestContext) -> &'static str {
    if cx.read(|cx| cx.platform_info().os) == gpui::OperatingSystem::Mac {
        "cmd-s"
    } else {
        "ctrl-s"
    }
}

/// Wait out the panel's background git read (a real child process) until `selector`
/// is drawn.
fn wait_for(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    for _ in 0..500 {
        cx.run_until_parked();
        draw_window(cx);
        if let Some(bounds) = cx.debug_bounds(selector) {
            return bounds;
        }
        std::thread::yield_now();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(10));
    }
    panic!("{selector} is never drawn");
}

fn click(cx: &mut VisualTestContext, bounds: gpui::Bounds<gpui::Pixels>) {
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn wire_git_panel_commit_selected_request_by_name(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (workspace, cx) = boot(cx);
    cx.executor().allow_parking();
    open_folder(cx, &workspace, &fixture.root);

    // Edit "Alpha orders" in the app: quick-open it by name, change its URL, save.
    cx.dispatch_action(ToggleQuickOpen);
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_input(EDITED_NAME);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    draw_window(cx);
    cx.simulate_keystrokes("end");
    cx.simulate_input("/v2");
    cx.run_until_parked();
    let keys = save_keys(cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    draw_window(cx);
    let edited_text =
        std::fs::read_to_string(fixture.root.join(&fixture.edited_file)).expect("the file reads");
    assert!(edited_text.contains("/orders/v2"), "the app saved the edit");

    // A teammate's tool changes "Beta orders" too: it must stay out of the commit.
    let mut other = fixture.other.clone();
    if let ItemBody::Request(Request::Http(request)) = &mut other.body {
        request.url = "https://api.example.test/orders/beta".to_string();
    }
    workspace_store::save_item(&fixture.root, &other).expect("the other edit lands");

    // `git::TogglePanel` through the app's own action handler opens the panel; the
    // window regaining focus re-reads the repository.
    cx.dispatch_action(pustman_actions::git::TogglePanel);
    cx.deactivate_window();
    cx.update(|window, _cx| window.activate_window());
    let edited_row: &'static str = format!("git-row-{}", fixture.edited_file.display()).leak();
    let other_row: &'static str = format!("git-row-{}", fixture.other_file.display()).leak();
    wait_for(cx, edited_row);
    let other_bounds = wait_for(cx, other_row);

    // Leave "Beta orders" out (its row selected, Space unchecks it); "Alpha orders"
    // stays checked.
    click(cx, other_bounds);
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    draw_window(cx);

    // The message box sits right above the Commit button: click into it and type.
    let commit = wait_for(cx, "git-panel-commit");
    click(
        cx,
        gpui::Bounds::new(
            gpui::point(commit.center().x, commit.origin.y - gpui::px(36.)),
            gpui::size(gpui::px(1.), gpui::px(1.)),
        ),
    );
    cx.simulate_input(MESSAGE);
    cx.run_until_parked();
    draw_window(cx);
    click(cx, commit);

    // The commit lands: wait for the panel's git child to finish.
    let mut subject = String::new();
    for _ in 0..500 {
        cx.run_until_parked();
        subject = git(&fixture.root, &["log", "-1", "--format=%s"]);
        if subject.trim() == MESSAGE {
            break;
        }
        std::thread::yield_now();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        subject.trim(),
        MESSAGE,
        "git log -1 carries the panel's message"
    );
    let committed = git(&fixture.root, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(
        committed.trim(),
        fixture.edited_file.display().to_string(),
        "only the checked request's file is committed"
    );
    let status = git(&fixture.root, &["status", "--porcelain"]);
    assert!(
        status.contains(&fixture.other_file.display().to_string()),
        "the unchecked request stays changed in the working tree: {status}"
    );
}
