//! An OpenAPI document is bounded exactly like a Postman collection: JSON by the shared
//! byte scan, YAML while it is converted.

use crate::{ImportError, ImportLimits};

use super::parse_bounded;

fn nested_json(depth: usize) -> String {
    format!(
        "{{\"openapi\": \"3.0.3\", \"x\": {}{}}}",
        "[".repeat(depth),
        "]".repeat(depth)
    )
}

#[test]
fn a_json_document_nested_past_the_limit_is_refused_as_too_deep() {
    let limits = ImportLimits::default();
    assert_eq!(
        parse_bounded(nested_json(limits.max_depth).as_bytes(), &limits),
        Err(ImportError::TooDeep {
            limit: limits.max_depth
        })
    );
}

#[test]
fn a_json_document_at_the_limit_parses() {
    let limits = ImportLimits::default();
    assert!(parse_bounded(nested_json(limits.max_depth - 1).as_bytes(), &limits).is_ok());
}

#[test]
fn a_yaml_document_nested_past_the_limit_is_refused_as_too_deep() {
    let limits = ImportLimits::default();
    let yaml = format!(
        "openapi: 3.0.3\nx: {}{}\n",
        "[".repeat(limits.max_depth),
        "]".repeat(limits.max_depth)
    );
    assert_eq!(
        parse_bounded(yaml.as_bytes(), &limits),
        Err(ImportError::TooDeep {
            limit: limits.max_depth
        })
    );
}

#[test]
fn an_oversized_document_is_refused_before_parsing_either_way() {
    let limits = ImportLimits {
        max_bytes: 16,
        ..ImportLimits::default()
    };
    for document in ["{\"openapi\": \"3.0.3\"}", "openapi: 3.0.3\ninfo: {}\n"] {
        assert!(matches!(
            parse_bounded(document.as_bytes(), &limits),
            Err(ImportError::TooLarge { limit: 16, .. })
        ));
    }
}
