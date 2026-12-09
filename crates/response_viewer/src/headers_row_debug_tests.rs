//! A header row's `Debug` never prints a credential header's value.

use gpui::SharedString;

use super::HeaderRow;

const SECRET: &str = "session-REDACTED-example";

fn row(name: &'static str, value: String) -> HeaderRow {
    HeaderRow {
        name: SharedString::new_static(name),
        value: value.into(),
        occurrence: 0,
    }
}

#[test]
fn test_header_row_debug_masks_cookie_and_authorization_values() {
    for name in ["Set-Cookie", "Cookie", "Authorization"] {
        let debug = format!("{:?}", row(name, format!("id={SECRET}")));
        assert!(
            !debug.contains(SECRET),
            "{name} leaked through Debug: {debug}"
        );
        assert!(
            debug.contains(name),
            "Debug still names the header: {debug}"
        );
    }
}

#[test]
fn test_header_row_debug_keeps_an_ordinary_value() {
    let debug = format!("{:?}", row("Content-Type", "application/json".to_string()));
    assert!(debug.contains("application/json"), "{debug}");
}
