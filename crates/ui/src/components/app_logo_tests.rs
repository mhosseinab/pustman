use super::{APP_ICON, AppLogoSize, SYMBOL_DARK, SYMBOL_LIGHT};

#[test]
fn test_logo_sizes_match_the_figma_boards() {
    assert_eq!(AppLogoSize::TitleBar.side_px(), 24.);
    assert_eq!(AppLogoSize::Welcome.side_px(), 56.);
}

#[test]
fn test_logo_art_is_embedded_multi_colour_svg() {
    for image in [&*SYMBOL_DARK, &*SYMBOL_LIGHT, &*APP_ICON] {
        assert_eq!(image.format(), gpui::ImageFormat::Svg);
        let text = std::str::from_utf8(image.bytes()).expect("svg is utf-8");
        assert!(text.contains("#FF7548"), "the crab body keeps its orange");
    }
}

#[test]
fn test_light_symbol_swaps_ivory_claws_to_graphite() {
    let dark = std::str::from_utf8(SYMBOL_DARK.bytes()).expect("utf-8");
    let light = std::str::from_utf8(SYMBOL_LIGHT.bytes()).expect("utf-8");
    assert!(dark.contains("#FFF8EE"));
    assert!(!light.contains("#FFF8EE"));
    assert!(light.contains("#191C25"));
}
