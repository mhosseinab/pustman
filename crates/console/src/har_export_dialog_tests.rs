//! The Export HAR dialog: the selected entry exports redacted, "Include secret
//! values" is unavailable (the Console stores masked values only), Cancel writes nothing, a failed write toasts, and the masker's refusal
//! warning reaches the user.

use std::path::PathBuf;

use api_model::SecretValues;
use gpui::{Entity, TestAppContext, VisualTestContext};
use ui::components::banner::banner_message_selector;
use ui::components::toast::toast_message_selector;
use ui::test_support::{draw_window, init_test};
use workspace::Workspace;

use super::{CANCEL_SELECTOR, CONFIRM_SELECTOR, EXPORT_LABEL, HarExportDialog};
use crate::{ConsoleEntry, ConsoleLevel};

const FAKE_TOKEN: &str = "token-REDACTED-example";

fn entry(url: &str) -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(api_model::Method::Get),
        url: url.to_string(),
        status: Some(200),
        time: Some(std::time::Duration::from_millis(12)),
        size: Some(2),
        raw_request: format!(
            "GET {url} HTTP/1.1\r\nAuthorization: Bearer {FAKE_TOKEN}\r\nHost: api.test\r\n\r\n"
        ),
        raw_response: "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nok".to_string(),
    }
}

fn open_dialog(
    selected: Option<ConsoleEntry>,
    all: Vec<ConsoleEntry>,
    secrets: SecretValues,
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
                HarExportDialog::new(selected, all, secrets, path, weak, cx)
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

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    draw_window(cx);
    let bounds = cx.debug_bounds(selector).expect("the control is drawn");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn dialog_open(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| workspace.read(cx).modal_layer().is_open())
}

fn shows(selector: String, cx: &mut VisualTestContext) -> bool {
    draw_window(cx);
    let selector: &'static str = selector.leak();
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn export_selected_writes_redacted_har(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("pustman-console.har");
    let selected = entry("https://api.test/selected");
    let all = vec![entry("https://api.test/other"), selected.clone()];
    let (workspace, dialog, cx) =
        open_dialog(Some(selected), all, SecretValues::new(), path.clone(), cx);
    assert_eq!(cx.read(|cx| dialog.read(cx).confirm_label()), EXPORT_LABEL);

    click(CONFIRM_SELECTOR, cx);

    let written = std::fs::read_to_string(&path).expect("the HAR file is written");
    let har: serde_json::Value = serde_json::from_str(&written).expect("valid JSON");
    let entries = har["log"]["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 1, "only the selected entry is exported");
    assert_eq!(entries[0]["request"]["url"], "https://api.test/selected");
    assert!(
        !written.contains(FAKE_TOKEN),
        "the Authorization value is masked"
    );
    assert!(!dialog_open(&workspace, cx), "success closes the dialog");
    assert!(shows(
        toast_message_selector("Exported 1 entry to pustman-console.har"),
        cx
    ));
}

#[gpui::test]
fn include_secrets_requires_confirmation(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("secrets.har");
    let selected = entry("https://api.test/selected");
    let (workspace, dialog, cx) = open_dialog(
        Some(selected.clone()),
        vec![selected],
        SecretValues::new(),
        path.clone(),
        cx,
    );
    // The Console stores masked values only: the box is disabled, no state relabels the
    // button as a secrets export, and the file stays masked.
    assert_eq!(cx.read(|cx| dialog.read(cx).confirm_label()), EXPORT_LABEL);
    let (_, severity) = cx.read(|cx| dialog.read(cx).banner());
    assert_eq!(severity, ui::prelude::Severity::Info, "no risk banner");

    click(CONFIRM_SELECTOR, cx);

    let written = std::fs::read_to_string(&path).expect("the export writes");
    assert!(
        !written.contains(FAKE_TOKEN),
        "secrets never reach the file"
    );
    assert!(!dialog_open(&workspace, cx));
}

#[gpui::test]
fn cancel_confirmation_writes_nothing(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("cancelled.har");
    let selected = entry("https://api.test/selected");
    let (workspace, _dialog, cx) = open_dialog(
        Some(selected.clone()),
        vec![selected],
        SecretValues::new(),
        path.clone(),
        cx,
    );

    click(CANCEL_SELECTOR, cx);

    assert!(!path.exists(), "Cancel writes nothing");
    assert!(!dialog_open(&workspace, cx), "Cancel closes the dialog");
    let entries = std::fs::read_dir(directory.path())
        .expect("the dir reads")
        .count();
    assert_eq!(entries, 0, "not even a temp file is left behind");
}

#[gpui::test]
fn write_failure_shows_toast(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("missing-folder").join("out.har");
    let selected = entry("https://api.test/selected");
    let (workspace, _dialog, cx) = open_dialog(
        Some(selected.clone()),
        vec![selected],
        SecretValues::new(),
        path.clone(),
        cx,
    );

    click(CONFIRM_SELECTOR, cx);

    assert!(!path.exists());
    let toasts = cx.read(|cx| workspace.read(cx).toasts().read(cx).len());
    assert_eq!(toasts, 1, "the failure reaches the user");
    assert!(
        dialog_open(&workspace, cx),
        "the dialog stays so another path can be chosen"
    );
}

#[gpui::test]
fn refused_count_warning_is_shown(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("warned.har");
    // Too short to mask: the masker refuses it and counts the refusal.
    let secrets = SecretValues::from_values(["ab"]);
    assert!(
        secrets.refused_count() > 0,
        "the fixture holds a refused value"
    );
    let selected = entry("https://api.test/selected");
    let (_workspace, dialog, cx) =
        open_dialog(Some(selected.clone()), vec![selected], secrets, path, cx);

    let (warning, severity) = cx.read(|cx| dialog.read(cx).banner());
    assert_eq!(severity, ui::prelude::Severity::Warning);
    assert!(warning.contains("could not be masked"));
    assert!(shows(banner_message_selector(&warning), cx));
    assert_eq!(
        cx.read(|cx| dialog.read(cx).confirm_label()),
        super::EXPORT_ANYWAY_LABEL
    );
}
