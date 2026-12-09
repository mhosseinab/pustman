use super::*;

#[test]
fn test_a_secret_escaped_twice_for_json_inside_json_is_masked() {
    let secrets = SecretValues::from_values(["ab\"cd\\ef-REDACTED-example"]);
    // `{"body":"{\"token\":\"ab\\\"cd\\\\ef-REDACTED-example\"}"}` as the wire carries it.
    let text = r#"{"body":"{\"token\":\"ab\\\"cd\\\\ef-REDACTED-example\"}"}"#;
    let redacted = redact_text(text, &secrets);
    assert_eq!(
        redacted,
        format!(r#"{{"body":"{{\"token\":\"{MASK}\"}}"}}"#)
    );
}

#[test]
fn test_a_non_ascii_secret_is_masked_in_its_ensure_ascii_json_spelling() {
    let secrets = SecretValues::from_values(["pässwörd-REDACTED-example"]);
    for echoed in [
        r#"{"password":"pässwörd-REDACTED-example"}"#,
        r#"{"password":"pässwörd-REDACTED-example"}"#,
    ] {
        assert_eq!(
            redact_text(echoed, &secrets),
            format!(r#"{{"password":"{MASK}"}}"#),
            "the \\uXXXX spelling must be masked: {echoed}"
        );
    }
}

#[test]
fn test_a_secret_outside_the_basic_plane_is_masked_as_its_surrogate_pair() {
    let secrets = SecretValues::from_values(["key-🔑-REDACTED-example"]);
    let echoed = r#""key-🔑-REDACTED-example""#;
    assert_eq!(redact_text(echoed, &secrets), format!("\"{MASK}\""));
}
