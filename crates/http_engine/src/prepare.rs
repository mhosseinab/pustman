//! Preparing one send before the transport sees it: secrets first, then `{{variables}}`
//! and auth (PRD §7, REQ-VAR-SHARE-02, REQ-HTTP-06).
//!
//! [`prepare`] runs in the order that keeps an unset secret from ever reaching the wire.
//! It collects the secret names the request references — URL, enabled params and headers,
//! body text, the effective auth's fields, and the values those names resolve through —
//! reads the ones with no local value from the [`SecretStore`], and fails the whole send
//! as [`TransportError::UnresolvedSecret`] if any has none. Only then are variables
//! resolved and auth applied, so no partially prepared request exists (REQ-VAR-SHARE-02:
//! an unset secret is never sent as an empty string or a literal `{{name}}`).
//!
//! A secret value reaches this module for exactly two reasons: to be substituted into the
//! request, and to be carried in [`Prepared::secrets_used`] so everything downstream can
//! redact it. Nothing here logs, prints or formats one — not even a [`secrets::SecretError`],
//! whose text carries keychain ids.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use api_model::{
    Auth, Body, EffectiveAuth, GraphQlRequest, HttpRequest, KeyValue, OAuth2Auth, SecretValues,
    VariableKind, effective_auth,
};
use secrets::{SecretKey, SecretStore};
use variables::{Binding, DynamicValues, ScopeKind, ScopeStack, resolve, spans};

use crate::auth_pipeline;
use crate::body;
use crate::digest::DigestCredentials;
use crate::error::TransportError;
use crate::graphql;
use crate::oauth2_tokens;
use crate::pipeline::{PipelineError, Warning, resolve_request};
use crate::request::{Header, ResolvedRequest};
use crate::request_auth::{AppliedAuth, apply_auth_at, basic_credentials};

/// One request, ready for the transport.
///
/// `Debug` prints no values: [`ResolvedRequest`]'s `Debug` redacts and `secrets_used`
/// prints counts only, so a failure can log this as it is.
#[derive(Debug)]
pub struct Prepared {
    /// The request to send: every field resolved, auth applied.
    pub resolved: ResolvedRequest,
    /// What to tell the user: variables nothing resolved, TLS verification off
    /// (REQ-VAR-07, REQ-HTTP-10).
    pub warnings: Vec<Warning>,
    /// What the effective auth did. `Unsupported` and `Incomplete` added no credential;
    /// the caller reports them so no auth failure is ever sent silently (REQ-HTTP-06).
    pub auth: AppliedAuth,
    /// The values of every secret this send substitutes, for redaction downstream
    /// (history, Console, exports — `api_model::redact_text`). Never log them. A value
    /// too short or too mask-like to mask is refused by [`SecretValues`]; the caller that
    /// reports the send to the user warns when [`SecretValues::refused_count`] is not
    /// zero, because those values then appear unmasked.
    pub secrets_used: SecretValues,
    /// The resolved Digest credentials, when Digest applied: nothing was added to the
    /// request, and `HttpClient` answers the server's 401 challenge with these once.
    /// Their `Debug` prints the algorithm only.
    pub(crate) digest: Option<DigestCredentials>,
    /// The resolved OAuth 2.0 auth, when OAuth 2.0 applied: nothing was added to the
    /// request, and `HttpClient` sets the stored token — refreshed with this auth's token
    /// URL and client when it is about to expire — before the send. Its `Debug` masks
    /// the client secret and the password.
    pub(crate) oauth2: Option<OAuth2Auth>,
}

/// Prepare one send: fetch the secrets it references, resolve its `{{variables}}`, apply
/// its auth.
///
/// `ancestors` are the request's parents' auths, nearest first; `secret_key` names the
/// keychain entry of a secret variable given the winning variable's scope kind and name —
/// only the caller knows the workspace and scope ids. `dynamic` is the send's one
/// [`DynamicValues`] (REQ-VAR-05); this call generates nothing it does not substitute.
///
/// # Errors
///
/// [`TransportError::UnresolvedSecret`] — as [`PipelineError::Transport`] — when a
/// referenced secret has no local value and no stored one: the names alone are reported,
/// in first-reference order and without duplicates, and the transport is never called.
/// [`PipelineError::Resolve`] when variables form a cycle or nest too deep (REQ-VAR-06),
/// [`PipelineError::Transport`] when the resolved URL text does not parse. Nothing is
/// sent in any of those cases.
pub fn prepare(
    request: &HttpRequest,
    ancestors: &[&Auth],
    scopes: &ScopeStack,
    secrets: &dyn SecretStore,
    secret_key: &dyn Fn(ScopeKind, &str) -> Option<SecretKey>,
    dynamic: &mut DynamicValues,
) -> Result<Prepared, PipelineError> {
    prepare_with_body(
        request, ancestors, scopes, secrets, secret_key, dynamic, None,
    )
}

/// [`prepare`] for a GraphQL send (REQ-GQL-01): `request` is
/// [`crate::graphql::to_http_request`]'s, whose body text references every secret the
/// query, variables and operation name do, and the body that goes on the wire is
/// [`crate::graphql::resolved_body`] — resolved against the same stack, then encoded —
/// built before auth applies, so an auth that signs the body signs that one.
pub(crate) fn prepare_graphql(
    request: &HttpRequest,
    graphql: &GraphQlRequest,
    ancestors: &[&Auth],
    scopes: &ScopeStack,
    secrets: &dyn SecretStore,
    secret_key: &dyn Fn(ScopeKind, &str) -> Option<SecretKey>,
    dynamic: &mut DynamicValues,
) -> Result<Prepared, PipelineError> {
    prepare_with_body(
        request,
        ancestors,
        scopes,
        secrets,
        secret_key,
        dynamic,
        Some(graphql),
    )
}

/// [`prepare`], with the resolved body replaced by `graphql`'s when there is one.
fn prepare_with_body(
    request: &HttpRequest,
    ancestors: &[&Auth],
    scopes: &ScopeStack,
    secrets: &dyn SecretStore,
    secret_key: &dyn Fn(ScopeKind, &str) -> Option<SecretKey>,
    dynamic: &mut DynamicValues,
    graphql: Option<&GraphQlRequest>,
) -> Result<Prepared, PipelineError> {
    let effective = effective_auth_of(request, ancestors);
    let auth_templates = auth_field_templates(&effective);

    let mut references = ReferencedSecrets::new(scopes, secrets, secret_key);
    references.scan(&request.url);
    for template in row_templates(&request.params) {
        references.scan(template);
    }
    for template in row_templates(&request.headers) {
        references.scan(template);
    }
    match &request.body {
        Body::Raw { text, .. } => references.scan(text),
        Body::UrlEncoded { fields, .. } => {
            for template in row_templates(fields) {
                references.scan(template);
            }
        }
        // Every text a form-data field substitutes is scanned like any other, or a
        // secret in one would reach the wire as its literal placeholder (REQ-VAR-SHARE-02).
        Body::FormData { fields, .. } => {
            for field in fields.iter().filter(|field| field.enabled) {
                for template in [
                    field.key.as_str(),
                    field.value.as_deref().unwrap_or(""),
                    field.file.as_deref().unwrap_or(""),
                    field.content_type.as_deref().unwrap_or(""),
                ] {
                    references.scan(template);
                }
            }
        }
        // A binary body sends its file path unresolved: it carries no text
        // `resolve_request` substitutes.
        Body::None | Body::Binary { .. } | Body::Unsupported(_) => {}
    }
    for template in &auth_templates {
        references.scan(template);
    }
    if !references.missing.is_empty() {
        return Err(PipelineError::Transport(TransportError::UnresolvedSecret {
            names: references.missing,
        }));
    }
    let secrets_fetched = references.values;

    // Resolution reads one stack built from the caller's plus the fetched values: the
    // caller's `ScopeStack` has no insert API, and a rebuilt stack is the only way to put
    // a fetched secret value where `find` will resolve it without touching `variables`.
    let stack = scopes_with_secrets(scopes, &secrets_fetched);
    let ResolvedWithAuth {
        mut resolved,
        mut warnings,
        auth_texts,
    } = resolve_with_auth(request, &auth_templates, &stack, dynamic)?;
    if let Some(graphql) = graphql {
        resolved.body = graphql::resolved_body(graphql, &stack, dynamic)?;
    }
    // Signing runs on the request with every variable resolved and the GraphQL body in
    // place, so a signature covers the bytes that are sent (`auth_pipeline`).
    let mut wire_secrets = Vec::new();
    // OAuth 1.0 reads the body mode's Content-Type to tell a form body it may sign and
    // carry its parameters in (RFC 5849 §3.4.1.3.1); the list is rebuilt after signing.
    // It is the list as sent, disabled headers dropped: a disabled Content-Type means the
    // body is not sent as a form, so the signature must not treat it as one.
    resolved.auto_headers = sent_auto_headers(request, &resolved);
    let auth = apply_auth_at(
        &mut resolved,
        &request.auth,
        ancestors,
        |template| {
            auth_texts
                .get(template)
                .cloned()
                // Unreachable: the templates resolved here are exactly the ones
                // `apply_auth` resolves. An empty field makes it report `Incomplete`
                // instead of putting placeholder text in a credential.
                .unwrap_or_default()
        },
        SystemTime::now(),
        &mut wire_secrets,
    );
    // An auth that added no credential is told, never sent silently (REQ-HTTP-06).
    warnings.extend(Warning::for_auth(&auth));
    // The body mode's own headers are listed last: auth has added every header the user
    // did not type, and a user header of the same name wins over an auto one.
    resolved.auto_headers = sent_auto_headers(request, &resolved);
    let mut digest = None;
    let mut oauth2 = None;
    let mut secret_values: Vec<String> = secrets_fetched
        .into_iter()
        .map(|(_name, value)| value)
        .collect();
    if auth == AppliedAuth::Applied {
        let resolved = |field: &Option<String>| {
            field
                .as_deref()
                .and_then(|template| auth_texts.get(template))
                .cloned()
                .unwrap_or_default()
        };
        // An Auth-tab credential is a secret even when typed in directly rather than
        // through a `{{secret}}`: under a header the credential list does not name, in
        // the query, or echoed back in a body (httpbin `/headers`) it would otherwise
        // be stored in the clear.
        match &effective {
            EffectiveAuth::Basic { username, password } => {
                // The echo carries the Basic credential's base64 form, which the
                // resolved username and password never match, so the exact string the
                // auth sends is registered too. The password itself is registered as
                // well: a server or a debug endpoint can echo it in plain text.
                let password = resolved(password);
                secret_values.push(basic_credentials(&resolved(username), &password));
                secret_values.push(password);
            }
            EffectiveAuth::Bearer { token } => {
                let token = resolved(token);
                secret_values.push(format!("Bearer {token}"));
                secret_values.push(token);
            }
            EffectiveAuth::ApiKey { value, .. } => secret_values.push(resolved(value)),
            EffectiveAuth::Digest {
                username,
                password,
                algorithm,
            } => {
                let username = resolved(&Some(username.clone()));
                let password = resolved(&Some(password.clone()));
                // The computed `Authorization` value is registered once the challenge
                // is answered (`client.rs`); the password itself is never sent, but a
                // server or a typo can still echo it.
                secret_values.push(password.clone());
                digest = Some(DigestCredentials::new(username, password, *algorithm));
            }
            // What they sent — a signature, a token — exists only once signed:
            // `apply_auth_at` handed it over in `wire_secrets`, with the keys behind it.
            EffectiveAuth::AwsSigV4(_) | EffectiveAuth::JwtBearer(_) | EffectiveAuth::OAuth1(_) => {
                secret_values.append(&mut wire_secrets);
            }
            // The token is the client's to add and register (`oauth2_tokens`); the client
            // secret and password go only to the token endpoint, which nothing records.
            EffectiveAuth::OAuth2(auth) => {
                let mut auth = auth.clone();
                for field in oauth2_tokens::fields_mut(&mut auth) {
                    *field = auth_texts.get(field.as_str()).cloned().unwrap_or_default();
                }
                oauth2 = Some(auth);
            }
            EffectiveAuth::None | EffectiveAuth::Unsupported(_) => {}
        }
    }
    let secrets_used = SecretValues::from_values(secret_values);
    Ok(Prepared {
        resolved,
        warnings,
        auth,
        secrets_used,
        digest,
        oauth2,
    })
}

/// The warnings a send of `request` would carry before any secret is read: the request's
/// own — [`resolve_request`]'s — with the effective auth's unresolved `{{names}}` added to
/// its [`Warning::UnresolvedVariables`] (REQ-VAR-07). The pre-send check runs this so it
/// sees exactly the names [`prepare`] sees; `ancestors` are the request's parents' auths,
/// nearest first, as [`prepare`] takes them. No auth is applied and nothing is read from
/// the keychain, so an incomplete or unsupported auth is reported by the send itself.
///
/// # Errors
///
/// What [`resolve_request`] fails with, and a variable cycle in an auth field.
pub fn presend_warnings(
    request: &HttpRequest,
    ancestors: &[&Auth],
    scopes: &ScopeStack,
    dynamic: &mut DynamicValues,
) -> Result<Vec<Warning>, PipelineError> {
    let effective = effective_auth_of(request, ancestors);
    let resolved = resolve_with_auth(request, &auth_field_templates(&effective), scopes, dynamic)?;
    Ok(resolved.warnings)
}

/// The auth a send of `request` ends up using: its own, or the nearest ancestor's
/// through [`Auth::Inherit`] — the chain `apply_auth` walks too.
fn effective_auth_of(request: &HttpRequest, ancestors: &[&Auth]) -> EffectiveAuth {
    let chain: Vec<&Auth> = std::iter::once(&request.auth)
        .chain(ancestors.iter().copied())
        .collect();
    let (effective, _source) = effective_auth(&chain);
    effective
}

/// What [`resolve_with_auth`] produced.
struct ResolvedWithAuth {
    /// The request with every field resolved; auth not applied yet.
    resolved: ResolvedRequest,
    /// The request's warnings, the auth fields' unresolved names included.
    warnings: Vec<Warning>,
    /// Each auth field template's resolved text, for [`apply_auth`].
    auth_texts: BTreeMap<String, String>,
}

/// [`resolve_request`] plus the auth field templates, against one stack and one
/// [`DynamicValues`] so a `{{$guid}}` keeps one value across the request and its auth
/// (REQ-VAR-05). The auth fields resolve here rather than inside `apply_auth`'s closure
/// because that closure cannot carry a `ResolveError`: a cycle in an auth field fails
/// the send like one in any other field. Their unresolved names join the request's
/// [`Warning::UnresolvedVariables`] (REQ-VAR-07): an auth placeholder never goes out
/// unannounced.
fn resolve_with_auth(
    request: &HttpRequest,
    auth_templates: &[String],
    stack: &ScopeStack,
    dynamic: &mut DynamicValues,
) -> Result<ResolvedWithAuth, PipelineError> {
    let (resolved, mut warnings) = resolve_request(request, stack, dynamic)?;
    let mut auth_texts = BTreeMap::new();
    let mut unresolved = Vec::new();
    for template in auth_templates {
        let auth = resolve(template, stack, dynamic)?;
        unresolved.extend(auth.unresolved);
        auth_texts.insert(template.clone(), auth.text);
    }
    Warning::add_unresolved(&mut warnings, unresolved);
    Ok(ResolvedWithAuth {
        resolved,
        warnings,
        auth_texts,
    })
}

/// The effective auth's field templates: the text [`apply_auth`] will resolve (PRD
/// REQ-MODEL-01). An unsupported kind contributes nothing — its raw object is never read,
/// because it can hold credentials.
fn auth_field_templates(effective: &EffectiveAuth) -> Vec<String> {
    let fields: Vec<Option<&String>> = match effective {
        EffectiveAuth::None | EffectiveAuth::Unsupported(_) => Vec::new(),
        // Every field a signer reads, so a secret in any of them is fetched first and a
        // placeholder never reaches the signature (REQ-VAR-SHARE-02).
        EffectiveAuth::AwsSigV4(aws) => return auth_pipeline::sigv4_templates(aws),
        EffectiveAuth::JwtBearer(jwt) => return auth_pipeline::jwt_templates(jwt),
        EffectiveAuth::OAuth1(oauth1) => return auth_pipeline::oauth1_templates(oauth1),
        EffectiveAuth::OAuth2(auth) => {
            let mut auth = auth.clone();
            return oauth2_tokens::fields_mut(&mut auth)
                .into_iter()
                .map(|field| field.clone())
                .collect();
        }
        EffectiveAuth::Basic { username, password } => vec![username.as_ref(), password.as_ref()],
        EffectiveAuth::Bearer { token } => vec![token.as_ref()],
        EffectiveAuth::ApiKey { key, value, .. } => vec![key.as_ref(), value.as_ref()],
        EffectiveAuth::Digest {
            username, password, ..
        } => vec![Some(username), Some(password)],
    };
    fields.into_iter().flatten().cloned().collect()
}

/// The templates of a request table — params, headers, urlencoded fields: each enabled
/// row's key and value, in table order. A disabled row is not sent, so it references
/// nothing.
fn row_templates(rows: &[KeyValue]) -> Vec<&str> {
    rows.iter()
        .filter(|row| row.enabled)
        .flat_map(|row| [row.key.as_str(), row.value.as_deref().unwrap_or("")])
        .collect()
}

/// Every placeholder name of `template`, left to right. [`spans`] is the one placeholder
/// scanner in the workspace; this module only needs the names it lists.
fn names_in(template: &str, scopes: &ScopeStack) -> Vec<String> {
    spans(template, scopes)
        .into_iter()
        .map(|span| span.name)
        .collect()
}

/// The scope kind the winning variable of `name` lives in — [`SecretKey`] names a keychain
/// entry by scope — with the binding itself. The precedence rule is the one
/// [`ScopeStack::find`] applies: the narrowest enabled variable with this name wins.
fn bound_in<'a>(scopes: &'a ScopeStack, name: &str) -> Option<(ScopeKind, Binding<'a>)> {
    let binding = scopes.find(name)?;
    let scope = scopes.scopes().iter().find(|scope| {
        scope
            .variables
            .iter()
            .any(|variable| variable.enabled && variable.key == name)
    })?;
    Some((scope.kind, binding))
}

/// A [`ScopeStack`] that resolves against `scopes`' variables and reads values from the
/// caller's local values plus `secrets_fetched` (REQ-VAR-SHARE-01: a local value wins).
/// The clone is `ScopeStack`'s own, one copy shared with every other caller.
fn scopes_with_secrets(scopes: &ScopeStack, secrets_fetched: &[(String, String)]) -> ScopeStack {
    let mut stack = scopes.clone();
    for (name, value) in secrets_fetched {
        stack.set_local_value(name, value);
    }
    stack
}

/// The secrets a request references, gathered in one pass before anything else runs.
///
/// Every name is followed once, through the values it resolves to: `{{a}}` whose value is
/// `Bearer {{token}}` references `token` (REQ-VAR-01 substitutes both). A secret is read
/// from the store only when its winning binding carries no local value — every keychain
/// read can prompt the user (macOS) — and only names the request actually references are
/// read at all.
struct ReferencedSecrets<'a> {
    scopes: &'a ScopeStack,
    secrets: &'a dyn SecretStore,
    secret_key: &'a dyn Fn(ScopeKind, &str) -> Option<SecretKey>,
    /// Every name already followed, so a shared or looping reference is handled once.
    visited: BTreeSet<String>,
    /// Referenced secrets that have a value, in first-reference order: the name and the
    /// value the send will substitute.
    values: Vec<(String, String)>,
    /// Referenced secrets with no value at all, in first-reference order.
    missing: Vec<String>,
}

impl<'a> ReferencedSecrets<'a> {
    fn new(
        scopes: &'a ScopeStack,
        secrets: &'a dyn SecretStore,
        secret_key: &'a dyn Fn(ScopeKind, &str) -> Option<SecretKey>,
    ) -> Self {
        Self {
            scopes,
            secrets,
            secret_key,
            visited: BTreeSet::new(),
            values: Vec::new(),
            missing: Vec::new(),
        }
    }

    /// Follow every reference of `template`, depth first and left to right, so the names
    /// of [`Self::missing`] come out in first-reference order. References inside a value
    /// are followed too — they resolve at send time just like the template's own.
    fn scan(&mut self, template: &str) {
        let scopes = self.scopes;
        let mut frames = vec![names_in(template, scopes).into_iter()];
        while !frames.is_empty() {
            // The borrow `frames.last_mut()` hands out ends with this statement; the
            // `follow` below pushes new frames.
            let next = frames.last_mut().and_then(|frame| frame.next());
            match next {
                Some(name) => self.follow(&name, &mut frames),
                None => {
                    frames.pop();
                }
            }
        }
    }

    /// Record `name` when it is a secret, and continue into the value it resolves to.
    fn follow(&mut self, name: &str, frames: &mut Vec<std::vec::IntoIter<String>>) {
        if DynamicValues::is_dynamic_name(name) || !self.visited.insert(name.to_string()) {
            return;
        }
        let scopes = self.scopes;
        let Some((kind, binding)) = bound_in(scopes, name) else {
            return;
        };
        let is_secret = binding.variable.kind == VariableKind::Secret;
        // A secret with a local value is never read: the caller's value wins
        // (REQ-VAR-SHARE-01) and every keychain read can prompt the user.
        let value = match binding.value {
            Some(local) => Some(local.to_string()),
            None if is_secret => self.read_secret(kind, name),
            None => None,
        };
        if let Some(value) = &value {
            if is_secret {
                self.values.push((name.to_string(), value.clone()));
            }
            frames.push(names_in(value, scopes).into_iter());
        }
    }

    /// The stored value of a referenced secret, or `None` when there is no value to send:
    /// no key for this scope, nothing stored, or a keychain that cannot be reached — every
    /// failure is one outcome, "unresolved", and only the name is ever reported. A
    /// [`secrets::SecretError`] is never stringified: its text carries keychain ids.
    fn read_secret(&mut self, kind: ScopeKind, name: &str) -> Option<String> {
        let secret_key = self.secret_key;
        let secrets = self.secrets;
        let value = secret_key(kind, name).and_then(|key| match secrets.get(&key) {
            Ok(value) => Some(value.expose().to_string()),
            Err(_error) => None,
        });
        if value.is_none() {
            self.missing.push(name.to_string());
        }
        value
    }
}

/// The auto headers `resolved` goes out with: what the body mode and URL generate, minus
/// the ones the request's settings disable (REQ-HTTP-03).
///
/// `Decision:` this is the one place the rule lives. `prepare` is where "the request as
/// sent" is built, so the Console listing, `wire_auto_headers`, OAuth 1.0 signing and
/// every transport — `FakeTransport` included — see the same list. Filtering in
/// `reqwest_transport::wire_auto_headers` would cover the reqwest transport only, and
/// `body::auto_headers` describes what a body and URL generate, not what a request's
/// settings switch off.
fn sent_auto_headers(request: &HttpRequest, resolved: &ResolvedRequest) -> Vec<Header> {
    let mut headers = body::auto_headers(
        &request.body,
        &resolved.body,
        &resolved.url,
        &resolved.headers,
    );
    if let Some(settings) = &request.settings {
        headers.retain(|header| !settings.is_auto_header_disabled(&header.name));
    }
    headers
}

#[cfg(test)]
#[path = "prepare_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "prepare_disabled_auto_tests.rs"]
mod disabled_auto_tests;

#[cfg(test)]
#[path = "prepare_auth_warning_tests.rs"]
mod auth_warning_tests;

#[cfg(test)]
#[path = "prepare_graphql_tests.rs"]
mod graphql_tests;

#[cfg(test)]
#[path = "prepare_oauth1_disabled_content_type_tests.rs"]
mod oauth1_disabled_content_type_tests;

#[cfg(test)]
#[path = "prepare_basic_password_tests.rs"]
mod basic_password_tests;
