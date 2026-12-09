//! The unknown-format refusal leads with its verdict, before the long format list.

use super::{EXPECTED_FORMATS, unknown_format_message};

#[test]
fn an_unknown_file_is_told_what_it_is_not_before_the_format_list() {
    let message = unknown_format_message("other.json");
    assert!(
        message.starts_with(
            "Could not import other.json: it is not a Postman, OpenAPI or Swagger file"
        ),
        "{message}"
    );
    assert!(
        message.ends_with(&format!("{EXPECTED_FORMATS}.")),
        "{message}"
    );
}
