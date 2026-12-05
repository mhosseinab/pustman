//! The Export HAR dialog's keyboard, scope counts and masking: Enter on the
//! scope control (focused on open) exports, Escape closes without writing, "All entries"
//! counts what HAR records, Export is off while the write runs, an empty selection
//! disables "Selected entry", and URL userinfo and cookies never reach the file.

use std::path::PathBuf;

use api_model::SecretValues;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use crate::har_export_dialog::{HarExportDialog, HarScope, NO_ENTRIES_SELECTOR};
use crate::{ConsoleEntry, ConsoleLevel};

const FAKE_PASSWORD: &str = "password-REDACTED-example";
const FAKE_COOKIE: &str = "cookie-REDACTED-example";

fn http_entry(url: &str) -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(api_model::Method::Get),
        url: url.to_string(),
        status: Some(200),
        time: Some(std::time::Duration::from_millis(5)),
        size: Some(2),
        raw_request: format!(
            "GET {url} HTTP/1.1\r\nHost: api.test\r\nCookie: session={FAKE_COOKIE}\r\n\r\n"
        ),
        raw_response: format!(
            "HTTP/1.1 200 OK\r\nSet-Cookie: session={FAKE_COOKIE}\r\nContent-Type: text/plain\r\n\r\nok"
        ),
    }
}

fn websocket_entry() -> ConsoleEntry {
    ConsoleEntry {
        protocol: "websocket".to_string(),
        ..http_entry("wss://api.test/socket")
    }
}

fn open_dialog(
    selected: Option<ConsoleEntry>,
    all: Vec<ConsoleEntry>,
    path: PathBuf,
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<HarExportDialog>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        init_test(cx);
        text_input::init(cx);
        crate::init(cx);
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let weak = workspace.downgrade();
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, |_, cx| {
                HarExportDialog::new(selected, all, SecretValues::new(), path, weak, cx)
            });
        });
    });
    draw_window(cx);
    let dialog = cx
        .read(|cx| {
            workspace
                .read(cx)
                .modal_layer()
                .active_modal::<HarExportDialog>()
        })
        .expect("the dialog is open");
    (workspace, dialog, cx)
}

fn dialog_open(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| workspace.read(cx).modal_layer().is_open())
}

#[gpui::test]
fn test_enter_on_the_scope_control_exports(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("enter.har");
    let selected = http_entry("https://api.test/selected");
    let (workspace, _dialog, cx) =
        open_dialog(Some(selected.clone()), vec![selected], path.clone(), cx);

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    assert!(path.exists(), "Enter writes the file");
    assert!(!dialog_open(&workspace, cx), "success closes the dialog");
}

#[gpui::test]
fn test_escape_cancels_and_writes_nothing(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("escape.har");
    let selected = http_entry("https://api.test/selected");
    let (workspace, _dialog, cx) =
        open_dialog(Some(selected.clone()), vec![selected], path.clone(), cx);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    assert!(!dialog_open(&workspace, cx), "Escape closes the dialog");
    let written = std::fs::read_dir(directory.path())
        .expect("the dir reads")
        .count();
    assert_eq!(written, 0, "nothing is written");
}

#[gpui::test]
fn test_all_entries_counts_only_http_exchanges(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let all = vec![
        http_entry("https://api.test/one"),
        websocket_entry(),
        http_entry("https://api.test/two"),
    ];
    let (_workspace, dialog, cx) = open_dialog(None, all, directory.path().join("all.har"), cx);

    let (scope, count) = cx.read(|cx| {
        let dialog = dialog.read(cx);
        (dialog.scope(), dialog.scoped_count())
    });
    assert_eq!(scope, HarScope::All);
    assert_eq!(count, 2, "the WebSocket session is not a HAR entry");
    let label: &'static str = "har-scope-all";
    assert!(cx.debug_bounds(label).is_some());
}

#[gpui::test]
fn test_export_is_disabled_while_the_write_runs(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("inflight.har");
    let selected = http_entry("https://api.test/selected");
    let (_workspace, dialog, cx) =
        open_dialog(Some(selected.clone()), vec![selected], path.clone(), cx);
    assert!(cx.read(|cx| dialog.read(cx).can_export()));

    dialog.update(cx, |dialog, cx| dialog.export(cx));

    assert!(
        !cx.read(|cx| dialog.read(cx).can_export()),
        "a second Export cannot start while the first writes"
    );
    cx.run_until_parked();
    assert!(path.exists());
}

#[gpui::test]
fn test_written_file_masks_url_userinfo_and_cookies(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("masked.har");
    let selected = http_entry(&format!("https://user:{FAKE_PASSWORD}@api.test/private"));
    let (_workspace, _dialog, cx) =
        open_dialog(Some(selected.clone()), vec![selected], path.clone(), cx);

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let written = std::fs::read_to_string(&path).expect("the HAR file is written");
    assert!(!written.contains(FAKE_PASSWORD), "URL userinfo is masked");
    assert!(!written.contains(FAKE_COOKIE), "cookies are masked");
}

#[gpui::test]
fn test_empty_selection_disables_selected_and_shows_the_message(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let (_workspace, dialog, cx) =
        open_dialog(None, Vec::new(), directory.path().join("empty.har"), cx);

    let segment = cx
        .debug_bounds("har-scope-selected")
        .expect("the Selected segment is drawn");
    cx.simulate_click(segment.center(), Modifiers::none());
    cx.run_until_parked();
    dialog.update(cx, |dialog, cx| dialog.set_scope(HarScope::Selected, cx));
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| dialog.read(cx).scope()),
        HarScope::All,
        "with nothing selected, the Selected scope cannot be chosen"
    );
    assert!(!cx.read(|cx| dialog.read(cx).can_export()));
    assert!(
        cx.debug_bounds(NO_ENTRIES_SELECTOR).is_some(),
        "the empty scope says so inline"
    );
}
