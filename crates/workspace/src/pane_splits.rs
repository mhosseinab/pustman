//! The in-pane split sizes every editor shares: the request/response split of a
//! REST tab, the GraphQL tab's own request/response split and the GraphQL
//! Query-above-Variables rows.
//!
//! `Decision:` one app-wide value per split, not one per tab — dragging a handle sets the
//! layout every editor opens at, as the docks' sizes do. [`crate::Restore`] persists it in
//! the same `layout` row as the dock sizes and observes this global to save it.

use gpui::{App, Global};
use ui::components::resizable_split::{DEFAULT_SPLIT_FRACTION, clamp_split_fraction};

/// Board 103:1528 gives the Query editor the larger share of the stacked editors; 0.55
/// keeps the Variables section (its 28 px header over the editor, Figma 110:8333) above
/// its floor at 1200x800 so the rows handle can still move both ways.
const QUERY_VARIABLES_DEFAULT: f32 = 0.55;

/// A GraphQL tab's request share by default: the Explorer then lists at least 15 rows
/// at 1280x800, where the REST default would leave it about ten.
pub const GRAPHQL_REQUEST_RESPONSE_DEFAULT: f32 = 0.62;

/// The shared split fractions; always clamped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneSplits {
    /// The share of a request tab the request pane takes, above the response.
    pub request_response: f32,
    /// The share of the GraphQL Query tab the Query editor takes, above Variables.
    pub query_variables: f32,
}

impl Default for PaneSplits {
    fn default() -> Self {
        Self {
            request_response: DEFAULT_SPLIT_FRACTION,
            query_variables: QUERY_VARIABLES_DEFAULT,
        }
    }
}

impl Global for PaneSplits {}

impl PaneSplits {
    /// The current fractions, or the defaults before anything set them.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Store new fractions (clamped). Observers — the layout saver, open editors — wake
    /// only when a value really moved.
    pub fn set(splits: Self, cx: &mut App) {
        let splits = Self {
            request_response: clamp_split_fraction(splits.request_response),
            query_variables: clamp_split_fraction(splits.query_variables),
        };
        if cx.try_global::<Self>() != Some(&splits) {
            cx.set_global(splits);
        }
    }
}

/// The GraphQL tab's own request/response split, apart from [`PaneSplits`] so a
/// GraphQL tab can open taller than a REST one. Persisted in the same layout row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphQlSplit {
    /// The share of a GraphQL tab the request pane takes, above the response.
    pub request_response: f32,
}

impl Default for GraphQlSplit {
    fn default() -> Self {
        Self {
            request_response: GRAPHQL_REQUEST_RESPONSE_DEFAULT,
        }
    }
}

impl Global for GraphQlSplit {}

impl GraphQlSplit {
    /// The current fraction, or the default before anything set it.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Store a new fraction (clamped); observers wake only when it really moved.
    pub fn set(split: Self, cx: &mut App) {
        let split = Self {
            request_response: clamp_split_fraction(split.request_response),
        };
        if cx.try_global::<Self>() != Some(&split) {
            cx.set_global(split);
        }
    }
}

/// The GraphQL Explorer panel's width when nothing set one (Figma 110:8333).
pub const GRAPHQL_EXPLORER_WIDTH_DEFAULT: f32 = 340.;
/// The narrowest and widest the Explorer panel is dragged to.
pub const GRAPHQL_EXPLORER_WIDTH_MIN: f32 = 240.;
pub const GRAPHQL_EXPLORER_WIDTH_MAX: f32 = 640.;

/// The GraphQL Explorer panel's width (design px) and whether it is folded to its
/// rail; app-wide like the splits, persisted in the same layout row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphQlExplorerLayout {
    pub width_px: f32,
    pub collapsed: bool,
}

impl Default for GraphQlExplorerLayout {
    fn default() -> Self {
        Self {
            width_px: GRAPHQL_EXPLORER_WIDTH_DEFAULT,
            collapsed: false,
        }
    }
}

impl Global for GraphQlExplorerLayout {}

impl GraphQlExplorerLayout {
    /// The current layout, or the default before anything set it.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Store a new layout (width clamped); observers wake only when it really moved.
    pub fn set(layout: Self, cx: &mut App) {
        let width_px = if layout.width_px.is_finite() {
            layout
                .width_px
                .clamp(GRAPHQL_EXPLORER_WIDTH_MIN, GRAPHQL_EXPLORER_WIDTH_MAX)
        } else {
            GRAPHQL_EXPLORER_WIDTH_DEFAULT
        };
        let layout = Self {
            width_px,
            collapsed: layout.collapsed,
        };
        if cx.try_global::<Self>() != Some(&layout) {
            cx.set_global(layout);
        }
    }
}
