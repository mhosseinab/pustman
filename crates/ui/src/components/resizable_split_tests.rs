use super::{
    DEFAULT_SPLIT_FRACTION, MAX_SPLIT_FRACTION, MIN_SPLIT_FRACTION, SplitAxis, clamp_split_fraction,
};

#[test]
fn test_split_fraction_clamps_into_twenty_to_eighty_percent() {
    assert_eq!(clamp_split_fraction(0.0), MIN_SPLIT_FRACTION);
    assert_eq!(clamp_split_fraction(1.0), MAX_SPLIT_FRACTION);
    assert_eq!(clamp_split_fraction(0.4), 0.4);
}

#[test]
fn test_a_corrupt_saved_fraction_falls_back_to_the_default() {
    assert_eq!(clamp_split_fraction(f32::NAN), DEFAULT_SPLIT_FRACTION);
    assert_eq!(clamp_split_fraction(f32::INFINITY), DEFAULT_SPLIT_FRACTION);
}

#[test]
fn test_arrow_keys_move_the_handle_five_percent_along_its_own_axis() {
    let down = SplitAxis::Vertical.fraction_after_key("down", 0.5);
    assert!(down.is_some_and(|value| (value - 0.55).abs() < 1e-6));
    let left = SplitAxis::Horizontal.fraction_after_key("left", 0.5);
    assert!(left.is_some_and(|value| (value - 0.45).abs() < 1e-6));
    assert_eq!(SplitAxis::Vertical.fraction_after_key("left", 0.5), None);
    assert_eq!(SplitAxis::Horizontal.fraction_after_key("up", 0.5), None);
    assert_eq!(
        SplitAxis::Vertical.fraction_after_key("down", MAX_SPLIT_FRACTION),
        Some(MAX_SPLIT_FRACTION)
    );
}
