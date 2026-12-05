use std::time::Duration;

use api_model::{MASK, Method, SecretValues};
use serde_json::Value;

use crate::har::export_har;
use crate::{ConsoleEntry, ConsoleLevel};

/// Obviously fake fixture values (`.agents/rules/tests.md`): one registered secret and one
/// bearer token kept out of `secrets`, so only the credential-header rule can hide it.
const REGISTERED_SECRET: &str = "token-REDACTED-example";
const UNREGISTERED_TOKEN: &str = "bearer-REDACTED-example";

fn http_entry() -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(Method::Post),
        url: format!("https://api.example.test/v1/users?token={REGISTERED_SECRET}&page=2"),
        status: Some(201),
        time: Some(Duration::from_millis(42)),
        size: Some(10),
        raw_request: format!(
            "POST https://api.example.test/v1/users?token={REGISTERED_SECRET}&page=2 HTTP/1.1\r\n\
             Content-Type: application/json\r\n\
             Authorization: Bearer {UNREGISTERED_TOKEN}\r\n\
             \r\n\
             {{\"password\": \"{REGISTERED_SECRET}\"}}"
        ),
        raw_response: "HTTP/1.1 201 Created\r\n\
                       Content-Type: application/json\r\n\
                       \r\n\
                       {\"id\": 7}\n"
            .to_string(),
    }
}

fn session_entry() -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "websocket".to_string(),
        method: None,
        url: "wss://echo.example.test/socket".to_string(),
        status: None,
        time: None,
        size: None,
        raw_request: "> hello".to_string(),
        raw_response: "< hello".to_string(),
    }
}

fn secrets() -> SecretValues {
    let secrets = SecretValues::from_values([REGISTERED_SECRET]);
    assert_eq!(
        secrets.refused_count(),
        0,
        "the fixture secret must be maskable"
    );
    secrets
}

fn parse(json: &str) -> Value {
    match serde_json::from_slice(json.as_bytes()) {
        Ok(value) => value,
        Err(error) => panic!("export is not JSON: {error}"),
    }
}

/// Assert without printing `haystack`: failure output must never carry the secret.
fn assert_absent(haystack: &str, needle: &str, what: &str) {
    assert!(!haystack.contains(needle), "{what} leaked into the HAR");
}

#[test]
fn har_has_required_1_2_fields() {
    let export = export_har(&[http_entry()], &secrets(), false);
    let har = parse(&export.json);
    let log = &har["log"];
    assert_eq!(log["version"], "1.2");
    assert_eq!(log["creator"]["name"], "Pustman");
    assert!(log["creator"]["version"].is_string());
    assert_eq!(log["entries"].as_array().map(Vec::len), Some(1));
    let entry = &log["entries"][0];
    for field in [
        "startedDateTime",
        "time",
        "request",
        "response",
        "cache",
        "timings",
    ] {
        assert!(!entry[field].is_null(), "entry misses {field}");
    }
    let request = &entry["request"];
    for field in [
        "method",
        "url",
        "httpVersion",
        "cookies",
        "headers",
        "queryString",
        "headersSize",
        "bodySize",
    ] {
        assert!(!request[field].is_null(), "request misses {field}");
    }
    assert_eq!(request["method"], "POST");
    assert_eq!(request["httpVersion"], "HTTP/1.1");
    assert_eq!(request["postData"]["mimeType"], "application/json");
    let response = &entry["response"];
    for field in [
        "status",
        "statusText",
        "httpVersion",
        "cookies",
        "headers",
        "content",
        "redirectURL",
        "headersSize",
        "bodySize",
    ] {
        assert!(!response[field].is_null(), "response misses {field}");
    }
    assert_eq!(response["status"], 201);
    assert_eq!(response["statusText"], "Created");
    assert_eq!(response["content"]["mimeType"], "application/json");
    assert_eq!(response["content"]["text"], "{\"id\": 7}\n");
    assert_eq!(response["bodySize"], 10);
    assert_eq!(entry["time"], 42.0);
}

#[test]
fn unmeasured_phases_are_minus_one() {
    let export = export_har(&[http_entry()], &secrets(), false);
    let har = parse(&export.json);
    let timings = &har["log"]["entries"][0]["timings"];
    // A Console entry records the total only, so every phase is "not available".
    for phase in [
        "blocked", "dns", "connect", "ssl", "send", "wait", "receive",
    ] {
        assert_eq!(timings[phase], -1, "{phase} must be -1, never estimated");
    }
    let mut untimed = http_entry();
    untimed.time = None;
    let har = parse(&export_har(&[untimed], &secrets(), false).json);
    assert_eq!(har["log"]["entries"][0]["time"], -1);
}

#[test]
fn secrets_are_masked_by_default() {
    let export = export_har(&[http_entry()], &secrets(), false);
    assert_absent(&export.json, REGISTERED_SECRET, "a registered secret");
    assert_absent(
        &export.json,
        UNREGISTERED_TOKEN,
        "an Authorization header value",
    );
    let har = parse(&export.json);
    let headers = &har["log"]["entries"][0]["request"]["headers"];
    let authorization = headers.as_array().and_then(|headers| {
        headers
            .iter()
            .find(|header| header["name"] == "Authorization")
    });
    assert_eq!(
        authorization.map(|header| &header["value"]),
        Some(&Value::from(MASK))
    );
    assert_eq!(export.warning, None);
}

#[test]
fn include_secrets_keeps_values() {
    let export = export_har(&[http_entry()], &secrets(), true);
    assert!(
        export.json.contains(REGISTERED_SECRET),
        "the secret was masked"
    );
    assert!(
        export.json.contains(UNREGISTERED_TOKEN),
        "the token was masked"
    );
    let har = parse(&export.json);
    let query = &har["log"]["entries"][0]["request"]["queryString"];
    assert_eq!(query[0]["name"], "token");
    assert_eq!(query[1]["value"], "2");
}

#[test]
fn refused_secret_count_produces_a_warning() {
    // "abc" is too short to mask, so it is refused and will appear unmasked.
    let secrets = SecretValues::from_values([REGISTERED_SECRET, "abc"]);
    assert_eq!(secrets.refused_count(), 1);
    let export = export_har(&[http_entry()], &secrets, false);
    let warning = export.warning.unwrap_or_default();
    assert!(
        warning.contains("1 secret"),
        "the warning must say how many: {warning}"
    );
}

#[test]
fn protocol_session_entries_are_skipped_and_counted() {
    let export = export_har(
        &[session_entry(), http_entry(), session_entry()],
        &secrets(),
        false,
    );
    assert_eq!(export.skipped_sessions, 2);
    let har = parse(&export.json);
    assert_eq!(har["log"]["entries"].as_array().map(Vec::len), Some(1));
    assert_eq!(har["log"]["entries"][0]["request"]["method"], "POST");
}
