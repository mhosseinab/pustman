//! Which importer a picked file goes to: Postman v2.1/v2.0, OpenAPI 3.x or
//! Swagger 2.0, JSON or YAML. The sniff reads the raw text only — no parse — so an
//! untrusted file meets the importer's own size and depth caps before anything builds a
//! tree from it.
//!
//! `Decision:` the sniff is textual, not a parse: a top-level `openapi` / `swagger` key
//! (a JSON `"openapi":` key anywhere, or a YAML key at column 0) routes to the OpenAPI /
//! Swagger importer whatever its version — that importer then names a version it does not
//! read, which says more than "unknown format". A misrouted file can only fail in the
//! importer, with its message; it can never skip `harden`.

use api_model::{
    Collection, ImportError, ImportLimits, ImportReport, OpenApiError, import_collection,
    import_openapi, import_swagger2,
};

#[cfg(test)]
#[path = "import_format_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "import_format_message_tests.rs"]
mod message_tests;

/// The formats the Import action reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImportFormat {
    Postman,
    OpenApi,
    Swagger2,
}

impl ImportFormat {
    /// How a refusal names the format the file claimed to be.
    fn label(self) -> &'static str {
        match self {
            ImportFormat::Postman => "Postman collection",
            ImportFormat::OpenApi => "OpenAPI 3 document",
            ImportFormat::Swagger2 => "Swagger 2.0 document",
        }
    }
}

/// What a file matching none of the formats is told: what the sniff looked for.
/// The one list of what the Import action accepts: both doors (the router in
/// `import_environment` and the collection importer) speak it.
pub(crate) const EXPECTED_FORMATS: &str = "expected a Postman collection (info._postman_id or \
     info.schema), a Postman environment or globals file (_postman_variable_scope), an \
     OpenAPI 3.x document (openapi: 3.*) or a Swagger 2.0 document (swagger: \"2.0\"), \
     as JSON or YAML";

/// What a file matching no accepted format is told. The short verdict leads, so the
/// toast's truncated line still says what is wrong; the full list follows for the
/// tooltip.
pub(crate) fn unknown_format_message(label: &str) -> String {
    format!(
        "Could not import {label}: it is not a Postman, OpenAPI or Swagger file — \
         {EXPECTED_FORMATS}."
    )
}

/// Why a file could not be imported, before any workspace write.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FormatError {
    /// The file matched no format the sniff knows.
    Unknown,
    /// The importer for `format` refused the file.
    Import(ImportFormat, ImportError),
    /// The document declares a version its importer does not read.
    UnsupportedVersion(ImportFormat, String),
}

/// Which format `bytes` claims to be, or `None` when it matches none.
pub(crate) fn sniff(bytes: &[u8]) -> Option<ImportFormat> {
    let text = String::from_utf8_lossy(bytes);
    if has_top_level_key(&text, "openapi") {
        Some(ImportFormat::OpenApi)
    } else if has_top_level_key(&text, "swagger") {
        Some(ImportFormat::Swagger2)
    } else if text.contains("\"_postman_id\"")
        || (text.contains("\"info\"") && text.contains("\"schema\""))
        || (text.contains("\"info\"") && text.contains("\"item\""))
    {
        Some(ImportFormat::Postman)
    } else {
        None
    }
}

/// A JSON `"key":` anywhere, or a YAML `key:` (bare or quoted) starting a line.
fn has_top_level_key(text: &str, key: &str) -> bool {
    let quoted = format!("\"{key}\"");
    let json = text.match_indices(&quoted).any(|(index, _)| {
        text.get(index + quoted.len()..)
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    });
    json || text.lines().any(|line| {
        [key, quoted.as_str(), &format!("'{key}'")]
            .iter()
            .any(|form| {
                line.strip_prefix(form)
                    .is_some_and(|rest| rest.starts_with(':'))
            })
    })
}

/// Sniff `bytes` and run the matching importer.
pub(crate) fn import_detected(
    bytes: &[u8],
    limits: &ImportLimits,
) -> Result<(Collection, ImportReport), FormatError> {
    let format = sniff(bytes).ok_or(FormatError::Unknown)?;
    let openapi_error = |error| match error {
        OpenApiError::Import(error) => FormatError::Import(format, error),
        OpenApiError::UnsupportedVersion(version) => {
            FormatError::UnsupportedVersion(format, version)
        }
    };
    match format {
        ImportFormat::Postman => {
            import_collection(bytes, limits).map_err(|error| FormatError::Import(format, error))
        }
        ImportFormat::OpenApi => import_openapi(bytes, limits).map_err(openapi_error),
        ImportFormat::Swagger2 => import_swagger2(bytes, limits).map_err(openapi_error),
    }
}

/// The toast a refusal earns: the file label and what went wrong. `too_large` is the
/// size-cap message the bounded read uses, so both doors say the same thing.
pub(crate) fn format_error_message(label: &str, error: &FormatError, too_large: String) -> String {
    match error {
        FormatError::Unknown => {
            format!(
                "Could not import {label}: the file is not a format Pustman imports — {EXPECTED_FORMATS}."
            )
        }
        FormatError::UnsupportedVersion(format, version) => format!(
            "Could not import {label}: the {} declares version {version}, which this build does not read.",
            format.label()
        ),
        FormatError::Import(_, ImportError::TooLarge { .. }) => too_large,
        FormatError::Import(_, ImportError::TooDeep { limit }) => {
            format!("Could not import {label}: the JSON nests deeper than {limit} levels.")
        }
        FormatError::Import(format, ImportError::Invalid(reason)) => format!(
            "Could not import {label}: the file is not a valid {} — {reason}.",
            format.label()
        ),
        FormatError::Import(_, ImportError::MissingField(field)) => {
            format!("Could not import {label}: the file is missing its {field} field.")
        }
    }
}
