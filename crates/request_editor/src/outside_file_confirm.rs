//! The confirm a send goes through when its body names a file that can point outside
//! the workspace — absolute, rooted, or climbing with `..` — and the user has not
//! confirmed it this session (`http_engine::ConfirmedBodyFiles`).
//!
//! Imported collections and pulled workspace files are untrusted: a planted body file
//! reference must not upload an arbitrary local file. The send stops and a bar above the
//! URL bar names the file(s) with "Upload and send" and dismiss; nothing is read until
//! the user confirms. A file the user picks through the body editor's file dialog is
//! confirmed by the pick, so it never asks.
//!
//! `Decision:` the bar is the unresolved-variable bar's shape (`unresolved_warning`):
//! inline, keyboard-reachable buttons, never a modal. The engine re-checks every send
//! (`http_engine::check_body_files_confirmed`), so a path that only resolves at send —
//! a `{{variable}}` in a form-data file — still cannot be read unconfirmed: the send
//! fails with an error saying so.

use std::path::PathBuf;

use api_model::Body;
use gpui::{AnyElement, Context, Window};
use http_engine::{ConfirmedBodyFiles, needs_confirmation};
use ui::prelude::*;

use crate::RequestEditor;

/// Test hook: the bar.
pub const OUTSIDE_FILE_SELECTOR: &str = "outside-file-confirm";

/// Test hook: its "Upload and send" button.
pub const OUTSIDE_FILE_SEND_SELECTOR: &str = "outside-file-confirm-send";

/// Test hook: its dismiss button.
pub const OUTSIDE_FILE_DISMISS_SELECTOR: &str = "outside-file-confirm-dismiss";

/// The body's file references that need the user's confirmation before a send reads
/// them, in body order.
pub fn unconfirmed_body_files(body: &Body, cx: &App) -> Vec<PathBuf> {
    let confirmed = ConfirmedBodyFiles::snapshot(cx);
    let files: Vec<&str> = match body {
        Body::Binary { file, .. } => vec![file.as_str()],
        Body::FormData { fields, .. } => fields
            .iter()
            .filter(|field| field.enabled)
            .filter_map(|field| field.file.as_deref())
            .collect(),
        _ => Vec::new(),
    };
    let mut unconfirmed: Vec<PathBuf> = Vec::new();
    for file in files.into_iter().filter(|file| !file.is_empty()) {
        let path = PathBuf::from(file);
        if needs_confirmation(&path, &confirmed) && !unconfirmed.contains(&path) {
            unconfirmed.push(path);
        }
    }
    unconfirmed
}

impl RequestEditor {
    /// The files the bar is asking about, while it shows.
    pub fn outside_files_pending(&self) -> &[PathBuf] {
        &self.outside_files
    }

    /// "Upload and send": confirm the named files for this session, then send.
    pub(crate) fn confirm_outside_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for file in std::mem::take(&mut self.outside_files) {
            ConfirmedBodyFiles::confirm(file, cx);
        }
        self.start_send(cx);
        window.focus(&self.focus_handle, cx);
    }

    /// Dismiss: nothing is read or sent.
    pub(crate) fn dismiss_outside_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.outside_files.clear();
        cx.notify();
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn render_outside_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.outside_files.is_empty() {
            return None;
        }
        let names = self
            .outside_files
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        let line = format!(
            "This request uploads a file outside the workspace: {names}. Only send it if \
             you trust where the request came from."
        );
        Some(
            h_flex()
                .id(ElementId::Name(SharedString::new_static(
                    OUTSIDE_FILE_SELECTOR,
                )))
                .debug_selector(|| OUTSIDE_FILE_SELECTOR.to_string())
                .items_center()
                .min_w_0()
                .gap(DynamicSpacing::Base03.rems(cx))
                .px(DynamicSpacing::Base03.rems(cx))
                .py(DynamicSpacing::Base02.rems(cx))
                .rounded_md()
                .border_1()
                .border_color(Severity::Warning.border(cx))
                .bg(Severity::Warning.background(cx))
                .tooltip(Tooltip::text(SharedString::from(names)).builder())
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Small)
                        .color(Color::Warning),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(SharedString::from(line))
                            .size(LabelSize::Small)
                            .color(Color::Warning)
                            .truncate(),
                    ),
                )
                .child(
                    div()
                        .debug_selector(|| OUTSIDE_FILE_SEND_SELECTOR.to_string())
                        .child(
                            Button::new(
                                "outside-file-send",
                                SharedString::new_static("Upload and send"),
                            )
                            .size(ButtonSize::Medium)
                            .style(ButtonStyle::Outlined)
                            .tooltip(Tooltip::text(SharedString::new_static(
                                "Allow these files for this session and send",
                            )))
                            .on_click(cx.listener(
                                |this, _event, window, cx| this.confirm_outside_files(window, cx),
                            )),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| OUTSIDE_FILE_DISMISS_SELECTOR.to_string())
                        .child(
                            IconButton::new(
                                "outside-file-dismiss",
                                IconName::X,
                                Tooltip::text(SharedString::new_static(
                                    "Do not send; dismiss this warning",
                                )),
                            )
                            .on_click(cx.listener(
                                |this, _event, window, cx| this.dismiss_outside_files(window, cx),
                            )),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
#[path = "outside_file_confirm_tests.rs"]
mod tests;
