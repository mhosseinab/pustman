//! The item diff tab. Diffs reach the panel through an in-memory backend (git
//! children cannot run under GPUI's test scheduler, the Decision); the masking test
//! computes its diff with the real `item_diff` on a temp repository first, outside the
//! scheduler, so the redaction it checks is the production path.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use api_model::SecretValues;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use smol::process::Command;
use ui::prelude::*;
use ui::test_support::{draw_window, init_test, press_key};
use workspace::Workspace;

use super::{ABSENT, ItemDiffView, NO_FIELD_CHANGES_ID, PARSE_ERROR_ID};
use crate::changes::{Change, ChangeKind, FileState};
use crate::commands::Branch;
use crate::item_diff::{
    DiffBase, DiffContent, DiffLine, FieldChange, FieldValues, ItemDiff, LineTag, item_diff,
};
use crate::panel::{Answer, GitBackend, GitPanel, RepositoryState};

const REQUEST_PATH: &str = "collections/orders/list-orders.json";

#[derive(Clone)]
struct DiffBackend(ItemDiff);

impl GitBackend for DiffBackend {
    fn read(&self, _root: PathBuf) -> Answer<Option<RepositoryState>> {
        let change = Change {
            path: self.0.path.clone(),
            original_path: None,
            index: FileState::Unmodified,
            worktree: FileState::Modified,
            kind: ChangeKind::Modified,
            name: Some("List orders".to_owned()),
        };
        Box::pin(std::future::ready(Ok(Some(RepositoryState {
            branch: "main".to_owned(),
            changes: vec![change],
        }))))
    }
    fn commit(&self, _: PathBuf, _: Vec<PathBuf>, _: Vec<PathBuf>, _: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn fetch(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn pull(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn push(&self, _: PathBuf) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn branches(&self, _: PathBuf) -> Answer<Vec<Branch>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn switch_branch(&self, _: PathBuf, _: String) -> Answer<()> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn item_diff(&self, _: PathBuf, _: PathBuf) -> Answer<Option<ItemDiff>> {
        Box::pin(std::future::ready(Ok(Some(self.0.clone()))))
    }
}

fn line(tag: LineTag, text: &str) -> DiffLine {
    DiffLine {
        tag,
        text: text.to_owned(),
    }
}

/// Board 95:1275, state 1: a modified request.
fn modified_diff() -> ItemDiff {
    ItemDiff {
        path: PathBuf::from(REQUEST_PATH),
        has_old: true,
        has_new: true,
        content: DiffContent::Fields(vec![
            FieldChange {
                field: "url".to_owned(),
                values: FieldValues::Value {
                    old: Some("{{base_url}}/orders?limit=20".to_owned()),
                    new: Some("{{base_url}}/orders?status=processing".to_owned()),
                },
            },
            FieldChange {
                field: "header X-Trace".to_owned(),
                values: FieldValues::Value {
                    old: None,
                    new: Some("on".to_owned()),
                },
            },
            FieldChange {
                field: "body".to_owned(),
                values: FieldValues::Lines(vec![
                    line(LineTag::Unchanged, "{"),
                    line(LineTag::Deleted, "  \"page\": 1"),
                    line(LineTag::Inserted, "  \"page\": 1,"),
                    line(LineTag::Inserted, "  \"sort\": \"-created_at\""),
                    line(LineTag::Unchanged, "}"),
                ]),
            },
        ]),
    }
}

/// Board 95:1275, state 2: the file is not a valid request.
fn raw_diff() -> ItemDiff {
    ItemDiff {
        path: PathBuf::from("environments/legacy.json"),
        has_old: true,
        has_new: true,
        content: DiffContent::Raw {
            lines: vec![
                line(LineTag::Unchanged, "{"),
                line(LineTag::Deleted, "  \"values\": []"),
                line(LineTag::Inserted, "  \"values\": ["),
                line(LineTag::Unchanged, "}"),
            ],
            error: "working copy does not parse: expected `,` or `}` at line 4 column 3".to_owned(),
        },
    }
}

/// A workspace window with the panel in its left dock, read, and the diff opened.
fn open_diff(
    cx: &mut TestAppContext,
    diff: ItemDiff,
) -> (Entity<GitPanel>, Entity<Workspace>, &mut VisualTestContext) {
    cx.update(init_test);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let panel = cx.update(|window, cx| {
        let panel = cx.new(|cx| {
            GitPanel::new(
                Arc::new(DiffBackend(diff)),
                workspace.downgrade(),
                window,
                cx,
            )
        });
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), window, cx);
            workspace.left_dock().clone().update(cx, |dock, cx| {
                dock.show_panel(crate::panel::PANEL_ID, window, cx);
            });
        });
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.set_root(Some(PathBuf::from("/work/commerce-api")), cx)
    });
    cx.run_until_parked();
    draw_window(cx);
    (panel, workspace, cx)
}

fn open_view(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<Entity<ItemDiffView>> {
    workspace.read_with(cx, |workspace, cx| {
        workspace
            .center_pane()
            .read(cx)
            .items()
            .find_map(|item| item.to_any_view().downcast::<ItemDiffView>().ok())
    })
}

fn show_diff(panel: &Entity<GitPanel>, cx: &mut VisualTestContext) {
    let focus = panel.read_with(cx, |panel, cx| panel.focus_handle(cx));
    cx.update(|window, cx| {
        window.focus(&focus, cx);
        focus.dispatch_action(&pustman_actions::git::ShowItemDiff, window, cx);
    });
    cx.run_until_parked();
    draw_window(cx);
}

#[gpui::test]
fn field_changes_render_old_and_new_values(cx: &mut TestAppContext) {
    let (panel, workspace, cx) = open_diff(cx, modified_diff());
    show_diff(&panel, cx);
    let view = open_view(&workspace, cx).expect("the diff opens as a tab");
    let (rows, blocks, title) = view.read_with(cx, |view, cx| {
        (
            view.field_rows().to_vec(),
            view.line_blocks().to_vec(),
            workspace::Item::tab_title(view, cx),
        )
    });
    assert_eq!(title.as_ref(), "Diff \u{b7} List orders");
    let pairs: Vec<(&str, &str, &str)> = rows
        .iter()
        .map(|row| (row.label.as_str(), row.old.as_str(), row.new.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            (
                "URL",
                "{{base_url}}/orders?limit=20",
                "{{base_url}}/orders?status=processing"
            ),
            ("Header \u{b7} X-Trace", ABSENT, "on"),
        ]
    );
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].title, "BODY");
    assert_eq!(
        blocks[0].lines.len(),
        5,
        "the body is drawn as its line diff"
    );
    for selector in [
        "git-diff-field-URL",
        "git-diff-field-URL-old",
        "git-diff-field-URL-new",
        "git-diff-line-0-1",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn");
    }
    assert!(cx.debug_bounds(NO_FIELD_CHANGES_ID).is_none());
}

fn git(root: &Path, arguments: &[&str]) {
    let output = smol::block_on(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Pustman Test"])
            .args(["-c", "user.email=test@example.invalid"])
            .args(arguments)
            .output(),
    )
    .expect("git runs");
    assert!(output.status.success(), "git {arguments:?} must succeed");
}

fn request_with_header(header_value: &str, note: &str) -> String {
    format!(
        "{{\n  \"type\": \"http\",\n  \"id\": \"01ARZ3NDEKTSV4RRFFQ69G5FB2\",\n  \"name\": \"List orders\",\n  \"method\": \"GET\",\n  \"url\": \"https://example.invalid/orders\",\n  \"headers\": [{{ \"key\": \"Authorization\", \"value\": \"{header_value}\" }}, {{ \"key\": \"X-Note\", \"value\": \"{note}\" }}]\n}}\n"
    )
}

#[gpui::test]
fn masked_secret_never_renders_plaintext(cx: &mut TestAppContext) {
    if smol::block_on(Command::new("git").arg("--version").output()).is_err() {
        println!("skipped: the git binary is not installed");
        return;
    }
    let directory = tempfile::tempdir().expect("a temporary directory");
    let root = directory.path();
    let file = root.join(REQUEST_PATH);
    std::fs::create_dir_all(file.parent().expect("a parent")).expect("directories");
    git(root, &["init", "-b", "main"]);
    std::fs::write(
        &file,
        request_with_header("Bearer token-REDACTED-old", "old note token-REDACTED-old"),
    )
    .expect("written");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    std::fs::write(
        &file,
        request_with_header("Bearer token-REDACTED-new", "new note token-REDACTED-new"),
    )
    .expect("written");
    let diff = smol::block_on(item_diff(
        root,
        Path::new(REQUEST_PATH),
        DiffBase::Head,
        &SecretValues::from_values(["token-REDACTED-old", "token-REDACTED-new"]),
    ))
    .expect("the diff is read")
    .expect("a repository");

    let (panel, workspace, cx) = open_diff(cx, diff);
    show_diff(&panel, cx);
    let view = open_view(&workspace, cx).expect("the diff opens as a tab");
    let drawn = view.read_with(cx, |view, _cx| {
        format!("{:?} {:?}", view.field_rows(), view.line_blocks())
    });
    assert!(!drawn.is_empty());
    for secret in ["token-REDACTED-old", "token-REDACTED-new"] {
        assert!(
            !drawn.contains(secret),
            "{secret} reached the view: {drawn}"
        );
    }
    assert!(
        drawn.contains(api_model::MASK),
        "a changed secret shows as changed, masked: {drawn}"
    );
}

#[gpui::test]
fn raw_fallback_shows_parse_error(cx: &mut TestAppContext) {
    let (panel, workspace, cx) = open_diff(cx, raw_diff());
    show_diff(&panel, cx);
    let view = open_view(&workspace, cx).expect("the diff opens as a tab");
    let (error, blocks, fields) = view.read_with(cx, |view, _cx| {
        (
            view.parse_error().map(str::to_owned),
            view.line_blocks().to_vec(),
            view.field_rows().len(),
        )
    });
    let error = error.expect("the parse error is shown");
    assert!(
        error.contains("expected `,` or `}` at line 4 column 3"),
        "{error}"
    );
    assert!(error.ends_with("Showing the raw text diff."), "{error}");
    assert_eq!(fields, 0);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].title, "RAW");
    assert!(
        cx.debug_bounds(PARSE_ERROR_ID).is_some(),
        "the banner is drawn"
    );
}

#[gpui::test]
fn enter_on_row_opens_diff_and_escape_returns_focus(cx: &mut TestAppContext) {
    let (panel, workspace, cx) = open_diff(cx, modified_diff());
    let list = panel.read_with(cx, |panel, _cx| panel.list_focus_handle().clone());
    cx.update(|window, cx| window.focus(&list, cx));
    draw_window(cx);
    press_key(cx, "enter");
    cx.run_until_parked();
    draw_window(cx);
    let view = open_view(&workspace, cx).expect("Enter opens the diff");
    let view_focus = view.read_with(cx, |view, cx| view.focus_handle(cx));
    assert!(
        cx.update(|window, _cx| view_focus.is_focused(window)),
        "the diff takes the keyboard"
    );

    press_key(cx, "escape");
    cx.run_until_parked();
    draw_window(cx);
    assert!(
        open_view(&workspace, cx).is_none(),
        "Escape closes the diff tab"
    );
    assert!(
        cx.update(|window, _cx| list.is_focused(window)),
        "focus returns to the row list"
    );
}
