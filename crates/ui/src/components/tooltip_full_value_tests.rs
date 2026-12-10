use super::*;

#[test]
fn test_a_title_that_already_reads_the_label_gets_no_repeated_meta_line() {
    let tooltip = Tooltip::text("Save this request").with_full_value("Save".into());
    assert_eq!(tooltip.meta, None);
}

#[test]
fn test_a_title_that_does_not_read_the_label_shows_it_as_the_meta_line() {
    let tooltip = Tooltip::text("Send the request").with_full_value("Copy as cURL".into());
    assert_eq!(tooltip.meta.as_deref(), Some("Copy as cURL"));
}
