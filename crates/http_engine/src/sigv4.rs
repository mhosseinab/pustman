//! AWS Signature Version 4 (PRD REQ-HTTP-06): signing a resolved request with an access
//! key, a secret key and an optional session token, for one region and service.
//!
//! The canonical request, the string to sign and the HMAC chain are `aws-sigv4`'s; this
//! module only maps our request onto it and the signing headers back. The clock is a
//! parameter so a signature is reproducible.
//!
//! What is signed: the method, the URL (scheme, host, port, path and query — never the
//! userinfo or fragment, which do not go on the wire), the host, the request's own
//! `headers` and the payload hash. `auto_headers` are not signed: the body mode adds them
//! after the user's headers, and AWS only checks the headers a signature names.
//!
//! The body is hashed only when its bytes are in memory. A file or `form-data` body is
//! streamed at send time — a multipart boundary does not even exist yet — so hashing it
//! would mean reading a whole file just to sign it. Such a body is refused with
//! [`SigV4Error::BodyNotHashable`] unless [`SigningOptions::unsigned_payload`] is set,
//! which signs `UNSIGNED-PAYLOAD` and reads nothing.
//!
//! Pure: no IO and no logging. The secret key never leaves this module; the session
//! token, the `Authorization` value and the signature go on the wire and are returned in
//! [`SigV4Signature`] so the caller can mask them ([`SigV4Signature::secret_values`]).

use std::fmt;
use std::time::SystemTime;

use api_model::AwsSigV4Auth;
use aws_credential_types::Credentials;
use aws_sigv4::http_request::{
    PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
    UriPathNormalizationMode,
};
use aws_sigv4::sign::v4;
use url::{Position, Url};

use crate::request::{Header, RequestBody, ResolvedRequest};

/// The header fields the signature itself consists of. Any the request already carries
/// are replaced, so a re-signed request holds exactly one of each.
const SIGNATURE_FIELDS: [&str; 4] = [
    "authorization",
    "x-amz-date",
    "x-amz-security-token",
    "x-amz-content-sha256",
];

/// How the payload is covered by the signature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigningOptions {
    /// Sign `UNSIGNED-PAYLOAD` instead of the body's SHA-256. Needed for a file or
    /// `form-data` body, and only accepted by services that allow it (S3 does). Implies
    /// the `x-amz-content-sha256` field: the server cannot rebuild the canonical request
    /// without being told the payload was not hashed.
    pub unsigned_payload: bool,
    /// Send the payload hash as `x-amz-content-sha256` and sign that field. S3 requires
    /// it; other services accept it.
    pub content_sha256_header: bool,
}

impl SigningOptions {
    /// The options `service` needs with the body hashed: S3 requires
    /// `x-amz-content-sha256`, other services do not.
    pub fn for_service(service: &str) -> Self {
        Self {
            unsigned_payload: false,
            content_sha256_header: is_s3(service),
        }
    }
}

/// A signature [`sign`] added to a request. Every field went on the wire and is a
/// credential for redaction purposes; `Debug` prints none of them.
#[derive(Clone, PartialEq, Eq)]
pub struct SigV4Signature {
    /// The whole `Authorization` value: `AWS4-HMAC-SHA256 Credential=…, Signature=…`.
    pub authorization: String,
    /// The hex signature alone, so a server echoing it in another shape is masked too.
    pub signature: String,
    /// The session token sent as `X-Amz-Security-Token`, when there was one.
    pub session_token: Option<String>,
}

impl SigV4Signature {
    /// Every value of this signature that went on the wire, for the caller to register as
    /// secrets of the send (History, Console and error reports mask them).
    pub fn secret_values(&self) -> Vec<&str> {
        let mut values = vec![self.authorization.as_str(), self.signature.as_str()];
        values.extend(self.session_token.as_deref());
        values
    }
}

impl fmt::Debug for SigV4Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigV4Signature")
            .field("session_token", &self.session_token.is_some())
            .finish_non_exhaustive()
    }
}

/// Why a request was not signed. None of these carries a credential or a request value;
/// the request is left exactly as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SigV4Error {
    /// A field AWS needs resolved to empty. The name is a static label, never a value.
    #[error("AWS Signature needs the {0}. Enter it in the Auth tab.")]
    MissingField(&'static str),
    /// The URL has no host, and the host is part of what is signed.
    #[error("AWS Signature needs a URL with a host, such as https://service.region.amazonaws.com.")]
    NoHost,
    /// The body is streamed at send time, so its hash is not known when signing.
    #[error(
        "A file or form-data body can't be hashed for AWS Signature without reading it all. \
         Turn on Unsigned payload, or send the body as raw text."
    )]
    BodyNotHashable,
    /// `aws-sigv4` rejected the request: a header name or value, or the URL, is not
    /// valid HTTP. Its own error is dropped because it can quote the offending value.
    #[error("The request could not be signed for AWS: a header or the URL is not valid HTTP.")]
    Invalid,
}

/// Sign `request` with `auth` at `now`, adding `X-Amz-Date`, `Authorization` and — when
/// `auth` has a session token or `options` ask for it — `X-Amz-Security-Token` and
/// `x-amz-content-sha256`. Any of those the request already had are replaced.
///
/// `auth`'s fields must already be resolved (no `{{variables}}`). An empty session token
/// counts as none.
///
/// # Errors
///
/// [`SigV4Error`]; `request` is unchanged on error.
pub fn sign(
    auth: &AwsSigV4Auth,
    request: &mut ResolvedRequest,
    now: SystemTime,
    options: SigningOptions,
) -> Result<SigV4Signature, SigV4Error> {
    for (value, field) in [
        (&auth.access_key, "access key"),
        (&auth.secret_key, "secret key"),
        (&auth.region, "region"),
        (&auth.service, "service"),
    ] {
        if value.is_empty() {
            return Err(SigV4Error::MissingField(field));
        }
    }
    // `aws-sigv4` panics on a URI without a host, so this is checked first.
    let uri = signing_uri(&request.url).ok_or(SigV4Error::NoHost)?;
    let body = match (&request.body, options.unsigned_payload) {
        (_, true) => SignableBody::UnsignedPayload,
        (RequestBody::None, false) => SignableBody::empty(),
        (RequestBody::Bytes(bytes), false) => SignableBody::Bytes(bytes),
        (RequestBody::File(_) | RequestBody::Multipart(_), false) => {
            return Err(SigV4Error::BodyNotHashable);
        }
    };

    let session_token = auth
        .session_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .map(str::to_string);
    let identity = Credentials::new(
        auth.access_key.as_str(),
        auth.secret_key.as_str(),
        session_token.clone(),
        None,
        "pustman",
    )
    .into();
    let mut settings = SigningSettings::default();
    if options.unsigned_payload || options.content_sha256_header {
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
    }
    // S3 signs the path as sent; every other service signs it normalised and encoded a
    // second time (AWS's rules for S3, as the AWS SDKs apply them).
    if is_s3(&auth.service) {
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
    }
    let params = v4::SigningParams::builder()
        .identity(&identity)
        .region(&auth.region)
        .name(&auth.service)
        .time(now)
        .settings(settings)
        .build()
        .map_err(|_| SigV4Error::Invalid)?
        .into();

    let kept: Vec<Header> = request
        .headers
        .iter()
        .filter(|header| !is_signature_field(&header.name))
        .cloned()
        .collect();
    let signable = SignableRequest::new(
        request.method.as_str(),
        uri,
        kept.iter()
            .map(|header| (header.name.as_str(), header.value.as_str())),
        body,
    )
    .map_err(|_| SigV4Error::Invalid)?;
    let (instructions, signature) = aws_sigv4::http_request::sign(signable, &params)
        .map_err(|_| SigV4Error::Invalid)?
        .into_parts();

    let (signing_headers, _) = instructions.into_parts();
    let mut authorization = None;
    let mut headers = kept;
    for header in signing_headers {
        if header.name().eq_ignore_ascii_case("authorization") {
            authorization = Some(header.value().to_string());
        }
        headers.push(Header::new(header.name(), header.value()));
    }
    let authorization = authorization.ok_or(SigV4Error::Invalid)?;
    request.headers = headers;
    Ok(SigV4Signature {
        authorization,
        signature,
        session_token,
    })
}

/// The URL as `aws-sigv4` signs it: scheme, host, port, path and query — what reaches the
/// server. `None` without a host.
fn signing_uri(url: &Url) -> Option<String> {
    url.host_str()?;
    Some(format!(
        "{}://{}",
        url.scheme(),
        &url[Position::BeforeHost..Position::AfterQuery]
    ))
}

fn is_signature_field(name: &str) -> bool {
    SIGNATURE_FIELDS
        .iter()
        .any(|field| name.eq_ignore_ascii_case(field))
}

/// The services that sign the path as S3 does: S3 itself, S3 Object Lambda, and S3
/// Express One Zone (`s3express`), whose directory-bucket keys follow S3's path rules.
/// `s3express`'s own session credentials (`CreateSession`) are not fetched here: give
/// them as the access key, secret key and session token.
fn is_s3(service: &str) -> bool {
    ["s3", "s3-object-lambda", "s3express"]
        .iter()
        .any(|name| service.eq_ignore_ascii_case(name))
}

#[cfg(test)]
#[path = "sigv4_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sigv4_s3_services_tests.rs"]
mod s3_services_tests;
