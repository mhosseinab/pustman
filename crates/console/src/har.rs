//! HAR 1.2 export of Console entries (REQ-CON-05).
//!
//! [`export_har`] turns the Console's HTTP entries into a HAR 1.2 document. Like
//! [`crate::export_text`] it redacts again whatever the producer already did — URL through
//! [`redact_url`], headers through [`redact_headers`], bodies through [`redact_text`] —
//! unless the user asked to include secrets. Timing phases the engine did not measure are
//! `-1`, HAR's "not available", never estimated: a Console entry keeps the total
//! only, so every phase is `-1`.
//!
//! Nothing here touches the disk (REQ-CON-06) and nothing here logs.

use api_model::{SecretValues, redact_headers, redact_text, redact_url};
use serde_json::{Value, json};

use crate::ConsoleEntry;
use crate::export::{normalize_raw, split_header_line, split_raw};

/// HAR's marker for a value that is not available.
const NOT_AVAILABLE: i64 = -1;

/// A Console entry carries no start instant, and HAR requires one; the epoch says
/// "unknown" without inventing a time.
const UNKNOWN_START: &str = "1970-01-01T00:00:00.000Z";

/// The result of [`export_har`]: the document plus what the UI must tell the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarExport {
    /// The HAR 1.2 JSON text.
    pub json: String,
    /// Shown to the user when some secrets could not be masked and appear in clear.
    pub warning: Option<String>,
    /// Protocol session entries (WebSocket, gRPC, …) left out: HAR models HTTP exchanges.
    pub skipped_sessions: usize,
}

/// Export the HTTP entries of `entries` as HAR 1.2, oldest first.
///
/// Unless `include_secrets`, every piece is redacted against `secrets` and the
/// credential-header rules. Entries of another protocol are skipped and counted; notice
/// entries (warnings, cancels) have no exchange to record and are skipped too.
pub fn export_har(
    entries: &[ConsoleEntry],
    secrets: &SecretValues,
    include_secrets: bool,
) -> HarExport {
    let redaction = (!include_secrets).then_some(secrets);
    let mut skipped_sessions = 0;
    let mut har_entries = Vec::new();
    for entry in entries {
        if entry.protocol != "http" {
            skipped_sessions += 1;
            continue;
        }
        if entry.raw_request.is_empty() {
            continue;
        }
        har_entries.push(har_entry(entry, redaction));
    }
    let document = json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Pustman", "version": env!("CARGO_PKG_VERSION") },
            "entries": har_entries,
        }
    });
    let refused = secrets.refused_count();
    let warning = (redaction.is_some() && refused > 0).then(|| {
        format!(
            "{refused} secret value(s) could not be masked and appear unmasked in this HAR file."
        )
    });
    HarExport {
        // `Value`'s alternate `Display` is pretty JSON and cannot fail.
        json: format!("{document:#}"),
        warning,
        skipped_sessions,
    }
}

/// One wire message split into start line, headers and body; CRLF folded to LF.
struct RawMessage {
    start_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RawMessage {
    fn parse(raw: &str, redaction: Option<&SecretValues>) -> Self {
        let normalized = normalize_raw(raw);
        let (head, body) = split_raw(&normalized);
        let body = body.unwrap_or_default();
        let mut lines = head.lines();
        let start_line = lines.next().unwrap_or_default().to_owned();
        let headers: Vec<(String, String)> = lines.filter_map(split_header_line).collect();
        match redaction {
            Some(secrets) => Self {
                start_line,
                headers: redact_headers(&headers, secrets),
                body: redact_text(body, secrets),
            },
            None => Self {
                start_line,
                headers,
                body: body.to_owned(),
            },
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn headers_json(&self) -> Vec<Value> {
        self.headers
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect()
    }
}

fn har_entry(entry: &ConsoleEntry, redaction: Option<&SecretValues>) -> Value {
    let url = match redaction {
        Some(secrets) => redact_url(&entry.url, secrets),
        None => entry.url.clone(),
    };
    let time = entry.time.map_or(json!(NOT_AVAILABLE), |time| {
        json!(time.as_secs_f64() * 1000.0)
    });
    json!({
        "startedDateTime": UNKNOWN_START,
        "time": time,
        "request": har_request(entry, &url, redaction),
        "response": har_response(entry, redaction),
        "cache": {},
        "timings": {
            "blocked": NOT_AVAILABLE,
            "dns": NOT_AVAILABLE,
            "connect": NOT_AVAILABLE,
            "ssl": NOT_AVAILABLE,
            "send": NOT_AVAILABLE,
            "wait": NOT_AVAILABLE,
            "receive": NOT_AVAILABLE,
        },
    })
}

fn har_request(entry: &ConsoleEntry, url: &str, redaction: Option<&SecretValues>) -> Value {
    let message = RawMessage::parse(&entry.raw_request, redaction);
    // Request line: `METHOD target HTTP/version`; the version is all we take from it — the
    // URL comes from the entry, already redacted as a URL.
    let http_version = message
        .start_line
        .split_whitespace()
        .nth(2)
        .unwrap_or_default();
    let method = entry
        .method
        .as_ref()
        .map_or_else(|| entry.protocol.to_uppercase(), ToString::to_string);
    let query_string: Vec<Value> = url::Url::parse(url)
        .map(|parsed| {
            parsed
                .query_pairs()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect()
        })
        .unwrap_or_default();
    let mut request = json!({
        "method": method,
        "url": url,
        "httpVersion": http_version,
        "cookies": [],
        "headers": message.headers_json(),
        "queryString": query_string,
        "headersSize": NOT_AVAILABLE,
        "bodySize": message.body.len(),
    });
    if !message.body.is_empty() {
        request["postData"] = json!({
            "mimeType": message.header("content-type").unwrap_or_default(),
            "text": message.body,
        });
    }
    request
}

fn har_response(entry: &ConsoleEntry, redaction: Option<&SecretValues>) -> Value {
    let message = RawMessage::parse(&entry.raw_response, redaction);
    // Status line: `HTTP/version code reason phrase`.
    let mut parts = message.start_line.splitn(3, ' ');
    let http_version = parts.next().unwrap_or_default();
    let status_text = parts.nth(1).unwrap_or_default();
    let body_size = entry.size.map_or(json!(NOT_AVAILABLE), |size| json!(size));
    json!({
        "status": entry.status.unwrap_or(0),
        "statusText": status_text,
        "httpVersion": http_version,
        "cookies": [],
        "headers": message.headers_json(),
        "content": {
            "size": message.body.len(),
            "mimeType": message.header("content-type").unwrap_or_default(),
            "text": message.body,
        },
        "redirectURL": message.header("location").unwrap_or_default(),
        "headersSize": NOT_AVAILABLE,
        "bodySize": body_size,
    })
}

#[cfg(test)]
#[path = "har_tests.rs"]
mod tests;
