//! The app's full-colour crab mark: Figma "Logo/Symbol" (4:366) in the title bar and
//! "Logo/App Icon" (4:341) on Welcome.
//!
//! The mark is multi-colour, so it is drawn with `img()` from embedded SVG bytes rather
//! than `svg()`, which tints every path one colour. Embedding the bytes (as [`crate::Icon`]
//! does) means it renders without an asset source installed, in tests too.

use std::sync::{Arc, LazyLock};

use gpui::{App, Image, ImageFormat, IntoElement, RenderOnce, Styled, Window, img};
use theme::{ActiveTheme, Appearance};

use crate::units::px_to_rems;

/// Title bar app mark side (Figma Shell/TitleBar 8:112, "app mark" 8:60: 24x24).
const TITLE_BAR_SIDE_PX: f32 = 24.;
/// Welcome logo side (Figma Welcome board 9:513, "Logo/App Icon" 9:476: 56x56).
const WELCOME_SIDE_PX: f32 = 56.;

// The SVGs' natural size is twice the drawn size so a 2x display stays crisp: GPUI
// rasterizes an `Image` SVG at its natural size and scales the bitmap.
static SYMBOL_DARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    svg_image(include_bytes!(
        "../../../../assets/logo/app-symbol-dark.svg"
    ))
});
/// Figma 4:366's description: the light theme swaps the ivory claws to graphite so they
/// stay visible on light surfaces.
static SYMBOL_LIGHT: LazyLock<Arc<Image>> = LazyLock::new(|| {
    svg_image(include_bytes!(
        "../../../../assets/logo/app-symbol-light.svg"
    ))
});
/// The app icon carries its own graphite tile, so one variant serves both themes.
static APP_ICON: LazyLock<Arc<Image>> =
    LazyLock::new(|| svg_image(include_bytes!("../../../../assets/logo/app-icon.svg")));

fn svg_image(bytes: &[u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))
}

/// Where the logo is drawn; each place has the size and art Figma draws there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppLogoSize {
    /// The crab symbol on transparent, at the title bar's left end.
    TitleBar,
    /// The app icon (crab on its tile) above Welcome's eyebrow.
    Welcome,
}

impl AppLogoSize {
    /// The side of the logo square, in px.
    pub fn side_px(self) -> f32 {
        match self {
            Self::TitleBar => TITLE_BAR_SIDE_PX,
            Self::Welcome => WELCOME_SIDE_PX,
        }
    }
}

/// The app's mark. Identity only: it runs nothing, so it takes no focus.
#[derive(Clone, Copy, Debug, IntoElement)]
pub struct AppLogo {
    size: AppLogoSize,
}

impl AppLogo {
    /// The logo as drawn at `size`.
    pub fn new(size: AppLogoSize) -> Self {
        Self { size }
    }

    /// Where it is drawn.
    pub fn size(&self) -> AppLogoSize {
        self.size
    }
}

impl RenderOnce for AppLogo {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let image = match (self.size, cx.theme().appearance()) {
            (AppLogoSize::Welcome, _) => APP_ICON.clone(),
            (AppLogoSize::TitleBar, Appearance::Dark) => SYMBOL_DARK.clone(),
            (AppLogoSize::TitleBar, Appearance::Light) => SYMBOL_LIGHT.clone(),
        };
        img(image).flex_none().size(px_to_rems(self.size.side_px()))
    }
}

#[cfg(test)]
#[path = "app_logo_tests.rs"]
mod tests;
