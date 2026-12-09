use super::release_date;

#[test]
fn an_rfc3339_published_at_shows_its_calendar_date() {
    assert_eq!(
        release_date("2026-12-01T09:30:00Z").as_deref(),
        Some("2026-12-01")
    );
}

#[test]
fn a_published_at_that_is_not_a_date_shows_no_date() {
    assert_eq!(release_date("not-a-date-at-all"), None);
    assert_eq!(release_date("2026-12-01"), None);
    assert_eq!(release_date(""), None);
}

#[test]
fn a_published_at_with_multibyte_text_shows_no_date_and_does_not_panic() {
    assert_eq!(release_date("ééééééééééé"), None);
}
