//! The status bar's update pill and its release popover (board "SPEC · Updates &
//! Contribute", states 1 and 2).
//!
//! The pill sits at the right end of the status bar only while [`UpdateChecker`] offers
//! a release: accent-tinted, "Update available · v…". A click, or Enter/Space on the
//! focused pill, opens a popover above it with the version, the release date, the notes
//! (scrollable plain text — release notes are untrusted and never rendered as markup),
//! [Skip this version] and [Download]. Download opens the Pustman download page in the browser;
//! Pustman never downloads or installs anything. The popover closes on Esc and on a
//! press outside it, like the other floating menus; it is never a modal.

use gpui::{
    Anchor, App, ClickEvent, Entity, EntityId, FocusHandle, Focusable as _, Global, KeyDownEvent,
    ScrollHandle, Subscription, WeakEntity, anchored, deferred, point,
};
use ui::components::form_field::cycle_focus;
use ui::prelude::*;
use ui::units::px_to_rems;
use workspace::Workspace;

use crate::current_version;
use crate::update_scheduler::UpdateChecker;

/// The debug selector (and element id) of the pill.
pub const UPDATE_PILL_SELECTOR: &str = "status-update-pill";

/// The debug selector of the open popover.
pub const RELEASE_POPOVER_SELECTOR: &str = "update-release-popover";

const POPOVER_WIDTH_PX: f32 = 330.;
const NOTES_MAX_HEIGHT_PX: f32 = 160.;
const NOTES_LINE_STEP_PX: f32 = 20.;

/// The popover's key context: Esc dispatches `ui::Cancel` here.
pub const RELEASE_POPOVER_CONTEXT: &str = "UpdateReleasePopover";

/// See the module docs.
pub struct UpdatePill {
    checker: Entity<UpdateChecker>,
    workspace: WeakEntity<Workspace>,
    open: bool,
    /// Whether the popover was open when the latest press on the pill began: the
    /// outside-press handler has closed it by the time the click lands, and that click
    /// must not reopen it.
    pressed_while_open: bool,
    pill_focus: FocusHandle,
    notes_focus: FocusHandle,
    skip_focus: FocusHandle,
    download_focus: FocusHandle,
    notes_scroll: ScrollHandle,
    _checker_observer: Subscription,
}

impl UpdatePill {
    pub fn new(
        checker: Entity<UpdateChecker>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observer = cx.observe(&checker, |this, checker, cx| {
            if checker.read(cx).available().is_none() {
                this.open = false;
            }
            this.sync_slot(cx);
            cx.notify();
        });
        Self {
            checker,
            workspace,
            open: false,
            pressed_while_open: false,
            pill_focus: cx.focus_handle(),
            notes_focus: cx.focus_handle().tab_stop(true),
            skip_focus: cx.focus_handle(),
            download_focus: cx.focus_handle(),
            notes_scroll: ScrollHandle::new(),
            _checker_observer: observer,
        }
    }

    /// The pill's text while a release is offered; `None` while it is hidden.
    pub fn label(&self, cx: &App) -> Option<SharedString> {
        self.checker
            .read(cx)
            .available()
            .map(|release| format!("Update available · v{}", release.version).into())
    }

    /// Hide the pill's status-bar slot while there is no release to offer, so an empty
    /// pill leaves no gap beside the other readouts.
    fn sync_slot(&self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let pill_id = cx.entity_id();
        let hidden = self.label(cx).is_none();
        let status_bar = workspace.read(cx).status_bar().clone();
        status_bar.update(cx, |bar, cx| bar.set_item_hidden(pill_id, hidden, cx));
    }

    /// Whether the release popover is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open the popover with focus on Download, or close it with focus back on the pill.
    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let open = open && self.checker.read(cx).available().is_some();
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            window.focus(&self.download_focus, cx);
        } else {
            window.focus(&self.pill_focus, cx);
        }
        cx.notify();
    }

    /// The popover's tab stops, in order; Tab and Shift-Tab wrap inside them.
    fn tab_order(&self) -> Vec<FocusHandle> {
        vec![
            self.notes_focus.clone(),
            self.skip_focus.clone(),
            self.download_focus.clone(),
        ]
    }

    /// Scroll the focused notes for `key`; `false` when the key is not a scroll key.
    fn scroll_notes(&self, key: &str) -> bool {
        let line = px(NOTES_LINE_STEP_PX);
        let page = px(NOTES_MAX_HEIGHT_PX - NOTES_LINE_STEP_PX);
        let delta = match key {
            "up" => line,
            "down" => -line,
            "pageup" => page,
            "pagedown" => -page,
            _ => return false,
        };
        let offset = self.notes_scroll.offset();
        let lowest = -self.notes_scroll.max_offset().y;
        let y = (offset.y + delta).min(px(0.)).max(lowest);
        self.notes_scroll.set_offset(point(offset.x, y));
        true
    }

    /// Open the download page in the browser while a release is offered.
    pub fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checker.read(cx).available().is_some() {
            cx.open_url(crate::DOWNLOAD_PAGE_URL);
        }
        self.set_open(false, window, cx);
    }

    /// Stop offering the shown version; a failed save becomes an error toast.
    pub fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self
            .checker
            .read(cx)
            .available()
            .map(|release| release.version.clone())
        else {
            return;
        };
        self.set_open(false, window, cx);
        let saved = self
            .checker
            .update(cx, |checker, cx| checker.skip(&version, cx));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            match saved.await {
                Ok(()) => {
                    // The pill is gone: focus must not stay on a vanished element.
                    this.update_in(cx, |pill, window, cx| {
                        let hidden = pill.checker.read(cx).available().is_none();
                        if hidden
                            && pill.pill_focus.is_focused(window)
                            && let Some(workspace) = pill.workspace.upgrade()
                        {
                            let handle = workspace.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        }
                    })?;
                }
                Err(error) => {
                    workspace.update(cx, |workspace, cx| {
                        workspace.show_toast(
                            format!("Couldn't skip v{version}: {error:#}"),
                            Severity::Error,
                            None,
                            cx,
                        );
                    })?;
                }
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    fn popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.checker.read(cx).available()?.clone();
        let released = release
            .published_at
            .as_deref()
            .and_then(release_date)
            .map(|date| format!("Released {date} · "))
            .unwrap_or_default();
        let subtitle = format!("{released}you have v{}", current_version());
        let notes = if release.notes_markdown.trim().is_empty() {
            SharedString::new_static("No release notes.")
        } else {
            SharedString::from(release.notes_markdown.clone())
        };
        let entity = cx.entity();
        let on_cancel = entity.clone();
        let on_tab = entity.clone();
        let on_notes_key = entity.clone();
        let on_outside = entity.clone();
        let on_skip = entity.clone();
        let on_download = entity;
        let surface = v_flex()
            .id(RELEASE_POPOVER_SELECTOR)
            .debug_selector(|| RELEASE_POPOVER_SELECTOR.to_owned())
            .key_context(RELEASE_POPOVER_CONTEXT)
            .aria_label(SharedString::from(format!(
                "Update available: Pustman v{}",
                release.version
            )))
            .elevation_2(cx)
            .occlude()
            .rounded_sm()
            .w(px_to_rems(POPOVER_WIDTH_PX))
            .mb(DynamicSpacing::Base02.rems(cx))
            .p(DynamicSpacing::Base08.rems(cx))
            .gap(DynamicSpacing::Base06.rems(cx))
            .on_action(move |_: &Cancel, window, cx| {
                on_cancel.update(cx, |pill, cx| pill.set_open(false, window, cx));
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let order = on_tab.read(cx).tab_order();
                if cycle_focus(&order, event, window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_mouse_down_out(move |_, window, cx| {
                on_outside.update(cx, |pill, cx| pill.set_open(false, window, cx));
            })
            .child(Label::new(format!("Pustman v{}", release.version)).size(LabelSize::Large))
            .child(
                Label::new(subtitle)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .id("update-release-notes")
                    .track_focus(&self.notes_focus)
                    .aria_label(SharedString::new_static("Release notes"))
                    .track_scroll(&self.notes_scroll)
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if on_notes_key.read(cx).scroll_notes(&event.keystroke.key) {
                            cx.stop_propagation();
                        }
                    })
                    .max_h(px_to_rems(NOTES_MAX_HEIGHT_PX))
                    .overflow_y_scroll()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().colors().border)
                    .bg(cx.theme().colors().editor_background)
                    .p(DynamicSpacing::Base06.rems(cx))
                    .child(Label::new(notes).size(LabelSize::Small)),
            )
            .child(
                h_flex()
                    .gap(DynamicSpacing::Base04.rems(cx))
                    .child(
                        Button::new("update-skip-version", "Skip this version")
                            .style(ButtonStyle::Outlined)
                            .size(ButtonSize::Medium)
                            .focus_handle(self.skip_focus.clone())
                            .on_click(move |_: &ClickEvent, window, cx| {
                                on_skip.update(cx, |pill, cx| pill.skip(window, cx));
                            }),
                    )
                    .child(
                        Button::new("update-download", "Download")
                            .style(ButtonStyle::Filled)
                            .size(ButtonSize::Medium)
                            .focus_handle(self.download_focus.clone())
                            .on_click(move |_: &ClickEvent, window, cx| {
                                on_download.update(cx, |pill, cx| pill.download(window, cx));
                            }),
                    ),
            )
            .child(
                Label::new(
                    "Download opens the Pustman download page in your browser. \
                     Pustman never installs updates itself.",
                )
                .size(LabelSize::XSmall)
                .color(Color::Muted),
            );
        Some(
            div()
                .absolute()
                .bottom_full()
                .right_0()
                .child(
                    deferred(
                        anchored()
                            .anchor(Anchor::BottomRight)
                            .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                            .child(surface),
                    )
                    .with_priority(1),
                )
                .into_any_element(),
        )
    }
}

impl Render for UpdatePill {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(label) = self.label(cx) else {
            return div().into_any_element();
        };
        let popover = if self.open { self.popover(cx) } else { None };
        let entity = cx.entity();
        let on_press = entity.clone();
        div()
            .id("status-update-pill-slot")
            .relative()
            .debug_selector(|| UPDATE_PILL_SELECTOR.to_owned())
            // Capture runs before the popover's outside-press handler closes it.
            .capture_any_mouse_down(move |_, _, cx| {
                on_press.update(cx, |pill, _| pill.pressed_while_open = pill.open);
            })
            .child(
                Button::new(UPDATE_PILL_SELECTOR, label)
                    .style(ButtonStyle::Tinted(TintColor::Accent))
                    .size(ButtonSize::Compact)
                    .start_icon(Icon::new(IconName::Download).size(IconSize::XSmall))
                    .aria_expanded(self.open)
                    .focus_handle(self.pill_focus.clone())
                    .tooltip(Tooltip::text("Show the new release"))
                    .on_click(move |_: &ClickEvent, window, cx| {
                        entity.update(cx, |pill, cx| {
                            let pressed_while_open = std::mem::take(&mut pill.pressed_while_open);
                            let open = !pill.open && !pressed_while_open;
                            pill.set_open(open, window, cx);
                        });
                    }),
            )
            .children(popover)
            .into_any_element()
    }
}

/// The windows that already have a pill, and the subscription that adds the next one.
#[derive(Default)]
struct PillWiring {
    started: bool,
    registered: Vec<EntityId>,
    subscriptions: Vec<Subscription>,
}

impl Global for PillWiring {}

/// Put a pill at the right end of every workspace window's status bar.
pub(crate) fn init(cx: &mut App) {
    if cx.default_global::<PillWiring>().started {
        return;
    }
    cx.default_global::<PillWiring>().started = true;
    cx.bind_keys([gpui::KeyBinding::new(
        "escape",
        Cancel,
        Some(RELEASE_POPOVER_CONTEXT),
    )]);
    let subscription = cx.observe_new::<Workspace>(|_workspace, _window, cx| {
        let workspace = cx.entity().downgrade();
        // Deferred so the pill lands after the readouts wired the same way: right end.
        cx.defer(move |cx| {
            add_pill(&workspace, cx);
        });
    });
    cx.default_global::<PillWiring>()
        .subscriptions
        .push(subscription);
}

/// Add the pill to one workspace's status bar, at most once. Returns it.
pub fn add_pill(workspace: &WeakEntity<Workspace>, cx: &mut App) -> Option<Entity<UpdatePill>> {
    let workspace_entity = workspace.upgrade()?;
    let checker = UpdateChecker::global(cx)?;
    let id = workspace_entity.entity_id();
    if cx.default_global::<PillWiring>().registered.contains(&id) {
        return None;
    }
    let pill = cx.new(|cx| UpdatePill::new(checker, workspace.clone(), cx));
    workspace_entity.update(cx, |workspace, cx| {
        workspace
            .status_bar()
            .update(cx, |bar, cx| bar.add_right_item(pill.clone(), cx));
    });
    pill.update(cx, |pill, cx| pill.sync_slot(cx));
    cx.default_global::<PillWiring>().registered.push(id);
    // Forget the window once it is gone, so the list only names live workspaces.
    cx.observe_release(&workspace_entity, move |_workspace, cx| {
        if cx.has_global::<PillWiring>() {
            cx.global_mut::<PillWiring>()
                .registered
                .retain(|registered| *registered != id);
        }
    })
    .detach();
    Some(pill)
}

/// The calendar date of a release's `published_at` (`2026-12-01`), or `None` when the
/// field is not an RFC 3339 timestamp — the popover then shows no date rather than
/// whatever the first characters happen to be.
pub(crate) fn release_date(published_at: &str) -> Option<String> {
    time::OffsetDateTime::parse(published_at, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|published| published.date().to_string())
}

#[cfg(test)]
#[path = "update_pill_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "update_pill_date_tests.rs"]
mod date_tests;

#[cfg(test)]
#[path = "update_pill_review_tests.rs"]
mod review_tests;

#[cfg(test)]
#[path = "update_pill_slot_tests.rs"]
mod slot_tests;

#[cfg(test)]
#[path = "update_pill_wiring_tests.rs"]
mod wiring_tests;

#[cfg(test)]
#[path = "update_pill_download_tests.rs"]
mod download_tests;
