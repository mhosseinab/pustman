//! How a test finds the variables editor now that it is a workspace tab: the
//! center pane's active item, when that item is an [`EnvEditor`]. One helper, so every
//! test file that used to ask the modal layer asks the same question of the pane.

use gpui::{App, Entity};
use workspace::Workspace;

use super::EnvEditor;

/// The variables editor the workspace is showing — its active tab — if one is.
pub(crate) fn active_editor(workspace: &Workspace, cx: &App) -> Option<Entity<EnvEditor>> {
    workspace
        .center_pane()
        .read(cx)
        .active_item()
        .and_then(|item| item.to_any_view().downcast::<EnvEditor>().ok())
}
