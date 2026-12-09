//! The compact Message log toolbar of the WebSocket tab (Figma page 105:22, "Log
//! toolbar"): a 220 px search field, an All / Sent / Received segmented control, a Filter
//! dropdown, then 24 px icon buttons (Pause, Copy, Export…, Clear) and the Abs / Rel
//! clock toggle at the end. The chip row ([`super`]) stays the other session tabs'.
//!
//! The Filter dropdown is a small popover, not a [`ContextMenu`]: it holds checkboxes and
//! a switch that stay open while they change. "Show types" hides message types through
//! [`SessionStore::set_hidden_kinds`]; "Show ping/pong" is the host's setting (the log
//! never sees the frames it hides), handed in with [`SessionLog::set_control_frames`].
//! Escape or a press outside closes it and focus goes back to the Filter button.
//!
//! Every control here runs the same handler as the chip row's, so the actions, the
//! clear confirmation and the export behave the same in both. Copy is the exception: here
//! it copies the rows the filters show (the design's), and a single payload is copied
//! from its expanded row or with the `CopyPayload` action.

use std::rc::Rc;

use api_model::SessionMessageKind;
use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, Role,
    Window, anchored, deferred,
};
use pustman_actions::message_log::{Clear, Export, Pause, Resume};
use ui::prelude::*;

use crate::child_id;
use crate::save_body::show_toast;
use crate::session_log::{SessionLog, TimeMode};
use crate::session_store::SessionDirection;

use super::CLEAR_BUTTON_SELECTOR;

/// The search field's width (Figma: 220 px).
const SEARCH_WIDTH_PX: f32 = 220.;

/// The Filter popover's width (Figma: 220 px).
const FILTER_MENU_WIDTH_PX: f32 = 220.;

/// The toolbar's row height: the icon buttons are 24 px inside it.
const TOOLBAR_HEIGHT_PX: f32 = 32.;
/// The search field, segmented track and Filter: the HTTP body toolbar's 28 px.
const CONTROL_HEIGHT_PX: f32 = 28.;
/// The filter menu (Figma 106:4382): 28 px rows, 4 px padding, 4 px under its trigger.
const MENU_ROW_HEIGHT_PX: f32 = 28.;
const MENU_PADDING_PX: f32 = 4.;
const MENU_OFFSET_PX: f32 = 4.;

/// Test hook: the count badge beside Filter while the type filter hides rows.
pub const FILTER_COUNT_SELECTOR: &str = "message-log-filter-count";

/// Test hook: the Filter popover.
pub const FILTER_MENU_SELECTOR: &str = "message-log-filter-menu";

/// The types the Filter popover lists, in order, with their labels.
pub const FILTER_KINDS: [(SessionMessageKind, &str); 4] = [
    (SessionMessageKind::Text, "Text"),
    (SessionMessageKind::Json, "JSON"),
    (SessionMessageKind::Binary, "Binary"),
    (SessionMessageKind::Event, "Events"),
];

type ControlFramesChanged = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// The host's ping/pong setting, shown as the popover's switch.
struct ControlFrames {
    shown: bool,
    on_change: ControlFramesChanged,
}

/// The compact toolbar's own state.
pub(crate) struct CompactToolbar {
    filter_menu_open: bool,
    filter_focus: FocusHandle,
    first_kind_focus: FocusHandle,
    control_frames: Option<ControlFrames>,
}

impl SessionLog {
    /// The toolbar's Copy (Figma WebSocket log): every row the filters show, as its
    /// summary line — time, direction, type, size and preview, tab-separated. A row's own
    /// payload is copied from its expanded view (and with the `CopyPayload` action).
    pub fn copy_visible_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<usize> = self.store.read(cx).filtered().to_vec();
        let lines: Vec<String> = rows
            .into_iter()
            .filter_map(|seq| self.summary(seq, cx))
            .map(|row| {
                format!(
                    "{}\t{}\t{}\t{}\t{}",
                    row.time, row.direction, row.kind, row.size, row.preview
                )
            })
            .collect();
        if lines.is_empty() {
            show_toast(
                window.window_handle(),
                "No rows to copy: the log is empty or the filters hide every row.",
                Severity::Warning,
                cx,
            );
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
    }

    /// Draw the compact toolbar (the WebSocket tab's) instead of the chip row.
    pub fn use_compact_toolbar(&mut self, cx: &mut Context<Self>) {
        self.toolbar.compact = Some(CompactToolbar {
            filter_menu_open: false,
            filter_focus: cx.focus_handle().tab_stop(true),
            first_kind_focus: cx.focus_handle().tab_stop(true),
            control_frames: None,
        });
        cx.notify();
    }

    /// Whether the compact toolbar is drawn.
    pub fn has_compact_toolbar(&self) -> bool {
        self.toolbar.compact.is_some()
    }

    /// Show the host's "Show ping/pong" setting as a switch in the Filter popover;
    /// `on_change` hears the new value.
    pub fn set_control_frames(
        &mut self,
        shown: bool,
        on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(compact) = self.toolbar.compact.as_mut() {
            compact.control_frames = Some(ControlFrames {
                shown,
                on_change: Rc::new(on_change),
            });
            cx.notify();
        }
    }

    /// The direction the segmented control shows: `None` is All.
    pub fn direction(&self) -> Option<SessionDirection> {
        self.toolbar.filter.direction
    }

    /// Show only `direction` (`None`: both).
    pub fn set_direction(&mut self, direction: Option<SessionDirection>, cx: &mut Context<Self>) {
        self.update_filter(|filter| filter.direction = direction, cx);
    }

    /// Show or hide one message type.
    pub fn toggle_hidden_kind(&mut self, kind: SessionMessageKind, cx: &mut Context<Self>) {
        let mut hidden = self.store.read(cx).hidden_kinds().to_vec();
        if let Some(position) = hidden.iter().position(|each| *each == kind) {
            hidden.remove(position);
        } else {
            hidden.push(kind);
        }
        self.store.update(cx, |store, cx| {
            store.set_hidden_kinds(hidden);
            cx.notify();
        });
        cx.notify();
    }

    /// Show every type and both directions again, and empty the search.
    pub fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.set_hidden_kinds(Vec::new());
            cx.notify();
        });
        self.clear_filters(&pustman_actions::message_log::ClearFilters, window, cx);
    }

    pub fn is_filter_menu_open(&self) -> bool {
        self.toolbar
            .compact
            .as_ref()
            .is_some_and(|compact| compact.filter_menu_open)
    }

    /// Open the Filter popover with focus on its first checkbox.
    pub fn open_filter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(compact) = self.toolbar.compact.as_mut() {
            compact.filter_menu_open = true;
            window.focus(&compact.first_kind_focus, cx);
            cx.notify();
        }
    }

    /// Close the Filter popover; focus goes back to the Filter button.
    pub fn close_filter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(compact) = self.toolbar.compact.as_mut()
            && compact.filter_menu_open
        {
            compact.filter_menu_open = false;
            window.focus(&compact.filter_focus, cx);
            cx.notify();
        }
    }

    /// The compact toolbar row and the filter error under it.
    pub(crate) fn render_compact_toolbar(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let compact = self.toolbar.compact.as_ref()?;
        let base = &self.base;
        let weak = cx.entity().downgrade();
        let colors = cx.theme().colors();
        let direction = self.toolbar.filter.direction;
        let store = self.store.read(cx);
        let hidden_kinds = store.hidden_kinds().to_vec();
        let types_active = !hidden_kinds.is_empty();
        let hidden_rows = store.len().saturating_sub(store.filtered().len());

        let search = self.toolbar.search.clone().map(|search| {
            let focus = gpui::Focusable::focus_handle(search.read(cx), cx);
            ui::components::form_field::field_box(&focus, window, cx)
                .flex_none()
                .w(px_to_rems(SEARCH_WIDTH_PX))
                .h(px_to_rems(CONTROL_HEIGHT_PX))
                .bg(colors.editor_background)
                .child(div().flex_1().min_w_0().child(search))
        });

        let segment = |name: &'static str, label: &'static str, value: Option<SessionDirection>| {
            let weak = weak.clone();
            let selected = direction == value;
            Button::new(child_id(base, name), label)
                .size(ButtonSize::Default)
                .style(if selected {
                    ButtonStyle::Outlined
                } else {
                    ButtonStyle::Subtle
                })
                .tooltip(Tooltip::text(match value {
                    None => "Show sent and received messages",
                    Some(SessionDirection::Sent) => "Show only sent messages",
                    Some(SessionDirection::Received) => "Show only received messages",
                }))
                .on_click(move |_event, _window, cx| {
                    if weak
                        .update(cx, |log, cx| log.set_direction(value, cx))
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                })
        };
        let segmented = h_flex()
            .flex_none()
            .h(px_to_rems(CONTROL_HEIGHT_PX))
            .items_center()
            .p(DynamicSpacing::Base02.rems(cx))
            .gap(DynamicSpacing::Base01.rems(cx))
            .rounded_sm()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.element_background)
            .child(segment("direction-all", "All", None))
            .child(segment(
                "direction-sent",
                "Sent",
                Some(SessionDirection::Sent),
            ))
            .child(segment(
                "direction-received",
                "Received",
                Some(SessionDirection::Received),
            ));

        let hidden_count = (types_active && hidden_rows > 0).then_some(hidden_rows);
        let filter_button = Button::new(child_id(base, "filter"), "Filter")
            .size(ButtonSize::Medium)
            .style(if types_active || compact.filter_menu_open {
                ButtonStyle::Tinted(TintColor::Accent)
            } else {
                ButtonStyle::Outlined
            })
            .aria_expanded(compact.filter_menu_open)
            .start_icon(Icon::new(IconName::Filter).size(IconSize::Small))
            .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::Small))
            .tooltip(
                Tooltip::text("Choose which message types show").hidden(compact.filter_menu_open),
            )
            .focus_handle(compact.filter_focus.clone())
            .on_click({
                let weak = weak.clone();
                move |_event, window, cx| {
                    if weak
                        .update(cx, |log, cx| {
                            if log.is_filter_menu_open() {
                                log.close_filter_menu(window, cx);
                            } else {
                                log.open_filter_menu(window, cx);
                            }
                        })
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                }
            });
        let badge = hidden_count.map(|count| {
            let label = SharedString::from(format!(
                "{count} {} hidden by the type filter",
                if count == 1 { "row" } else { "rows" }
            ));
            div()
                .id(child_id(base, "filter-count"))
                .debug_selector(|| FILTER_COUNT_SELECTOR.to_owned())
                .flex_none()
                .role(Role::Status)
                .aria_label(label.clone())
                .tooltip(Tooltip::text(label).builder())
                .child(Badge::new(SharedString::from(count.to_string())).severity(Severity::Info))
        });
        let filter = h_flex()
            .relative()
            .gap(DynamicSpacing::Base02.rems(cx))
            .child(filter_button)
            .children(badge)
            .children(
                compact
                    .filter_menu_open
                    .then(|| self.render_filter_menu(compact, &hidden_kinds, cx)),
            );

        let icon_button =
            |name: &'static str,
             icon: IconName,
             tooltip: &'static str,
             action: &'static dyn gpui::Action,
             apply: fn(&mut SessionLog, &mut Window, &mut Context<SessionLog>)| {
                let weak = weak.clone();
                IconButton::new(
                    child_id(base, name),
                    icon,
                    Tooltip::for_action(tooltip, action),
                )
                .size(ButtonSize::Default)
                .on_click(move |_event, window, cx| {
                    if weak.update(cx, |log, cx| apply(log, window, cx)).is_err() {
                        // Handled: the log went away with its window.
                    }
                })
            };
        let pause = if self.toolbar.paused {
            icon_button(
                "pause-resume",
                IconName::Play,
                "Resume: follow new messages to the bottom",
                &Resume,
                |log, window, cx| log.resume(&Resume, window, cx),
            )
        } else {
            icon_button(
                "pause-resume",
                IconName::Pause,
                "Pause: stop following new messages; they keep arriving",
                &Pause,
                |log, window, cx| log.pause(&Pause, window, cx),
            )
        }
        .focus_handle(self.toolbar.pause_focus.clone());
        let confirm = self.clear_confirm(cx);

        let (time_label, next) = match self.time_mode() {
            TimeMode::Absolute => ("Abs", TimeMode::Relative),
            TimeMode::Relative => ("Rel", TimeMode::Absolute),
        };
        let time_mode = Button::new(child_id(base, "time-mode"), time_label)
            .size(ButtonSize::Compact)
            .style(ButtonStyle::Subtle)
            .start_icon(Icon::new(IconName::Clock).size(IconSize::Small))
            .tooltip(Tooltip::text(match next {
                TimeMode::Relative => {
                    "Absolute time of day (UTC); switch to the time since the first message"
                }
                TimeMode::Absolute => "Time since the first message; switch to the time of day",
            }))
            .on_click({
                let weak = weak.clone();
                move |_event, _window, cx| {
                    if weak
                        .update(cx, |log, cx| log.set_time_mode(next, cx))
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                }
            });

        let row = h_flex()
            .w_full()
            .min_w_0()
            .h(px_to_rems(TOOLBAR_HEIGHT_PX))
            .items_center()
            .gap(DynamicSpacing::Base04.rems(cx))
            .children(search)
            .child(segmented)
            .child(filter)
            .child(div().flex_1())
            .child(pause)
            .child({
                let weak = weak.clone();
                IconButton::new(
                    child_id(base, "copy"),
                    IconName::Copy,
                    Tooltip::text("Copy the rows the filters show, one per line"),
                )
                .size(ButtonSize::Default)
                .on_click(move |_event, window, cx| {
                    if weak
                        .update(cx, |log, cx| log.copy_visible_rows(window, cx))
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                })
            })
            .child(icon_button(
                "export",
                IconName::Download,
                "Export… the session as JSON lines",
                &Export,
                |log, window, cx| log.export(&Export, window, cx),
            ))
            .child(
                div()
                    .relative()
                    .debug_selector(|| CLEAR_BUTTON_SELECTOR.to_owned())
                    .child(
                        icon_button(
                            "clear",
                            IconName::Trash,
                            "Clear: remove every message from the log",
                            &Clear,
                            |log, window, cx| log.clear(&Clear, window, cx),
                        )
                        .focus_handle(self.toolbar.clear_focus.clone()),
                    )
                    .children(confirm),
            )
            .child(time_mode);

        let error = self
            .toolbar
            .filter_error
            .clone()
            .map(|error| Label::new(error).size(LabelSize::Small).color(Color::Error));
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(DynamicSpacing::Base02.rems(cx))
                .child(row)
                .children(error)
                .into_any_element(),
        )
    }

    fn render_filter_menu(
        &self,
        compact: &CompactToolbar,
        hidden_kinds: &[SessionMessageKind],
        cx: &Context<Self>,
    ) -> AnyElement {
        let base = &self.base;
        let weak = cx.entity().downgrade();
        let checkboxes = FILTER_KINDS
            .iter()
            .enumerate()
            .map(|(index, (kind, label))| {
                let kind = *kind;
                let weak = weak.clone();
                let toggle = Toggle::new(
                    child_id(base, format!("show-kind-{label}")),
                    SharedString::new_static(label),
                    ToggleState::from(!hidden_kinds.contains(&kind)),
                )
                .on_change(move |_state, _window, cx| {
                    if weak
                        .update(cx, |log, cx| log.toggle_hidden_kind(kind, cx))
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                });
                if index == 0 {
                    toggle.focus_handle(compact.first_kind_focus.clone())
                } else {
                    toggle
                }
            })
            .collect::<Vec<_>>();
        let control_switch = compact.control_frames.as_ref().map(|control| {
            let on_change = control.on_change.clone();
            // The switch sits at the row's right end, its label at the left (Figma
            // 106:4382); the visible label names the hidden-label switch for AT.
            v_flex()
                .py(DynamicSpacing::Base02.rems(cx))
                .child(Divider::horizontal())
                .child(
                    h_flex()
                        .h(px_to_rems(MENU_ROW_HEIGHT_PX))
                        .px(DynamicSpacing::Base08.rems(cx))
                        .justify_between()
                        .child({
                            // Clicking the label flips the switch, as a toggle's own label does.
                            let on_change = on_change.clone();
                            let shown = control.shown;
                            div()
                                .id(child_id(base, "show-ping-pong-label"))
                                .flex_1()
                                .cursor_pointer()
                                .debug_selector(|| {
                                    ui::components::toggle::toggle_label_selector("Show ping/pong")
                                })
                                .on_click(move |_event, window, cx| {
                                    cx.stop_propagation();
                                    on_change(!shown, window, cx)
                                })
                                .child(
                                    Label::new(SharedString::new_static("Show ping/pong"))
                                        .size(LabelSize::Small),
                                )
                        })
                        .child(
                            Toggle::new(
                                child_id(base, "show-ping-pong"),
                                "Show ping/pong",
                                ToggleState::from(control.shown),
                            )
                            .kind(ToggleKind::Switch)
                            .label_hidden()
                            .on_change(move |state, window, cx| {
                                on_change(state.is_selected(), window, cx)
                            }),
                        ),
                )
        });
        let close_weak = weak.clone();
        let outside_weak = weak.clone();
        let reset_weak = weak;
        let menu = v_flex()
            .id(child_id(base, "filter-menu"))
            .debug_selector(|| FILTER_MENU_SELECTOR.to_owned())
            .w(px_to_rems(FILTER_MENU_WIDTH_PX))
            .font_ui(cx)
            .elevation_2(cx)
            .occlude()
            .rounded_md()
            .mt(px_to_rems(MENU_OFFSET_PX))
            .p(px_to_rems(MENU_PADDING_PX))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    if close_weak
                        .update(cx, |log, cx| log.close_filter_menu(window, cx))
                        .is_err()
                    {
                        // Handled: the log went away with its window.
                    }
                }
            })
            .on_mouse_down_out(move |_event, window, cx| {
                if outside_weak
                    .update(cx, |log, cx| log.close_filter_menu(window, cx))
                    .is_err()
                {
                    // Handled: the log went away with its window.
                }
            })
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation()
            })
            .child(
                h_flex()
                    .h(px_to_rems(MENU_ROW_HEIGHT_PX))
                    .px(DynamicSpacing::Base08.rems(cx))
                    .child(
                        Label::new(SharedString::new_static("Show types"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .children(checkboxes.into_iter().map(|toggle| {
                h_flex()
                    .h(px_to_rems(MENU_ROW_HEIGHT_PX))
                    .px(DynamicSpacing::Base08.rems(cx))
                    .child(toggle)
            }))
            .children(control_switch)
            .child(
                div()
                    .py(DynamicSpacing::Base02.rems(cx))
                    .child(Divider::horizontal()),
            )
            .child(
                Button::new(child_id(base, "reset-filters"), "Reset filters")
                    .size(ButtonSize::Medium)
                    .style(ButtonStyle::Subtle)
                    .label_color(Color::Accent)
                    .align_start()
                    .on_click(move |_event, window, cx| {
                        if reset_weak
                            .update(cx, |log, cx| log.reset_filters(window, cx))
                            .is_err()
                        {
                            // Handled: the log went away with its window.
                        }
                    }),
            );
        div()
            .absolute()
            .top_full()
            .left_0()
            .child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(DynamicSpacing::Base04.px(cx))
                        .child(menu),
                )
                .with_priority(1),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "log_toolbar_compact_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "log_toolbar_copy_rows_tests.rs"]
mod copy_rows_tests;

#[cfg(test)]
#[path = "log_toolbar_filter_count_tests.rs"]
mod filter_count_tests;
