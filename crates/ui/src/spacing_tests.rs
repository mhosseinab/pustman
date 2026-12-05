use super::*;

#[test]
fn test_base10_is_ten_pixels_at_default_density_and_scales_with_density() {
    assert_eq!(DynamicSpacing::Base10.pixels_at(UiDensity::Compact), 8.);
    assert_eq!(DynamicSpacing::Base10.pixels_at(UiDensity::Default), 10.);
    assert_eq!(
        DynamicSpacing::Base10.pixels_at(UiDensity::Comfortable),
        12.
    );
}
