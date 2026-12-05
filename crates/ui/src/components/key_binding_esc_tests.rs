use super::keycap_text;

#[test]
fn test_the_escape_keycap_reads_esc_and_other_keys_are_unchanged() {
    assert_eq!(keycap_text("Escape".to_string()), "Esc");
    assert_eq!(keycap_text("Enter".to_string()), "Enter");
}
