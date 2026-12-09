//! GraphQL over the HTTP engine (REQ-GQL-01): a [`GraphQlRequest`] goes on the wire as
//! `POST application/json {query, variables, operationName}` through the normal pipeline.
//!
//! The variables editor's text goes into the body as typed, so its `{{variables}}`
//! resolve as they do in an HTTP request's raw body — including an unquoted
//! `{"id": {{userId}}}`, which only becomes JSON once resolved. The query and operation
//! name resolve as plain text and are JSON-encoded afterwards ([`resolved_body`]), so a
//! resolved value can never end their string or add keys to the body.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_model::{Auth, Body, GraphQlRequest, HttpRequest, Method, RawLanguage};
use secrets::SecretStore;
use serde_json::value::RawValue;
use variables::{DynamicValues, ResolveError, ScopeStack, resolve, spans};

use crate::SecretKeyLookup;
use crate::request::RequestBody;

#[cfg(test)]
#[path = "graphql_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graphql_restore_tests.rs"]
mod restore_tests;

#[cfg(test)]
#[path = "graphql_restore_round_trip_tests.rs"]
mod restore_round_trip_tests;

#[cfg(test)]
#[path = "graphql_variables_shape_tests.rs"]
mod variables_shape_tests;
/// Everything one [`crate::HttpClient::send_graphql`] needs: [`crate::SendInput`] with the
/// GraphQL request in place of the HTTP one it is sent as.
pub struct GraphQlSendInput {
    /// The request to send, unresolved: `{{variables}}` in the URL, headers, query and
    /// variables resolve in [`crate::prepare`].
    pub request: GraphQlRequest,
    /// The request's parents' auths, nearest first (folder → … → collection).
    pub ancestors: Vec<Auth>,
    /// The variables the request resolves against.
    pub scopes: ScopeStack,
    /// Where a referenced secret's value comes from.
    pub secrets: Arc<dyn SecretStore>,
    /// The keychain key of a secret variable, as in [`crate::SendInput::secret_key`].
    pub secret_key: SecretKeyLookup,
}

/// The protocol a GraphQL send is listed under in History and the Console (REQ-GQL-01).
pub const PROTOCOL: &str = "graphql";

/// Why a [`GraphQlRequest`] cannot be built into an HTTP request.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphQlError {
    /// The variables editor's text is not a JSON value. `line` and `column` are 1-based
    /// and point into the text as the user typed it, so the editor can mark the spot.
    #[error(
        "The GraphQL variables are not valid JSON (line {line}, column {column}): {reason}. \
         Fix the variables, or clear them to send none."
    )]
    InvalidVariables {
        line: usize,
        column: usize,
        reason: String,
    },
}

/// The HTTP request `request` is sent as: `POST` with a raw JSON body
/// `{query, variables, operationName}`, the request's URL, headers, auth and settings.
/// Empty variables and an empty operation name are left out of the body, which the
/// GraphQL-over-HTTP spec allows for both.
///
/// # Errors
///
/// [`GraphQlError::InvalidVariables`] when the variables text is not JSON once every
/// `{{placeholder}}` is read as a value.
pub fn to_http_request(request: &GraphQlRequest) -> Result<HttpRequest, GraphQlError> {
    if !request.variables.trim().is_empty() {
        validate_variables(&request.variables)?;
    }
    let body = envelope(
        &request.query,
        &request.variables,
        request.operation_name.as_deref(),
    );
    Ok(HttpRequest {
        id: request.id,
        name: request.name.clone(),
        method: Method::Post,
        url: request.url.clone(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: request.headers.clone(),
        body: Body::Raw {
            language: RawLanguage::Json,
            text: body,
            extra: BTreeMap::new(),
        },
        auth: request.auth.clone(),
        settings: request.settings.clone(),
        examples: Vec::new(),
        extra: BTreeMap::new(),
    })
}

/// The body `{query, variables, operationName}`: `query` and `operation_name` are
/// JSON-encoded here, `variables` goes in as written. Blank variables and a blank
/// operation name are left out.
///
/// [`to_http_request`] builds it from the templates — the request as History keeps it —
/// and [`resolved_body`] from the resolved texts, the body that goes on the wire.
fn envelope(query: &str, variables: &str, operation_name: Option<&str>) -> String {
    let variables = variables.trim();
    let mut body = String::from("{\"query\":");
    body.push_str(&json_string(query));
    if !variables.is_empty() {
        body.push_str(",\"variables\":");
        body.push_str(variables);
    }
    if let Some(operation_name) = operation_name.filter(|name| !name.trim().is_empty()) {
        body.push_str(",\"operationName\":");
        body.push_str(&json_string(operation_name));
    }
    body.push('}');
    body
}

/// The body `request` goes on the wire with: the query and operation name resolved as
/// plain text and only then JSON-encoded, so a resolved `"`, `\` or line break stays
/// inside its string instead of ending it or adding keys. The variables resolve as typed,
/// like an HTTP raw JSON body: their placeholders stand for JSON values. `stack` and
/// `dynamic` are the send's own, so a `{{$guid}}` keeps one value across the request.
pub(crate) fn resolved_body(
    request: &GraphQlRequest,
    stack: &ScopeStack,
    dynamic: &mut DynamicValues,
) -> Result<RequestBody, ResolveError> {
    let query = resolve(&request.query, stack, dynamic)?.text;
    let variables = resolve(&request.variables, stack, dynamic)?.text;
    let operation_name = match request.operation_name.as_deref() {
        Some(template) => Some(resolve(template, stack, dynamic)?.text),
        None => None,
    };
    Ok(RequestBody::Bytes(
        envelope(&query, &variables, operation_name.as_deref()).into_bytes(),
    ))
}

/// `text` as a JSON string literal.
fn json_string(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

/// Check `variables` is JSON with every `{{placeholder}}` standing for a value. Each
/// placeholder is overwritten in place by `0` and spaces — the same byte length, so the
/// reported line and column still point into the text as typed — which is a valid value
/// outside a string and valid text inside one.
///
/// GraphQL takes the variables as one object (or `null`): any other JSON value is
/// refused, unless the whole text is a single placeholder standing for the object.
fn validate_variables(variables: &str) -> Result<(), GraphQlError> {
    let masked = mask_placeholders(variables);
    match serde_json::from_slice::<serde_json::Value>(masked.as_bytes()) {
        Ok(serde_json::Value::Object(_) | serde_json::Value::Null) => Ok(()),
        Ok(_) if is_one_placeholder(variables) => Ok(()),
        Ok(value) => {
            let start = variables.len() - variables.trim_start().len();
            let before = &variables[..start];
            let line = before.matches('\n').count() + 1;
            let column = before
                .rsplit('\n')
                .next()
                .map_or(0, |tail| tail.chars().count())
                + 1;
            Err(GraphQlError::InvalidVariables {
                line,
                column,
                reason: format!("expected an object, found {}", json_kind(&value)),
            })
        }
        Err(error) => Err(GraphQlError::InvalidVariables {
            line: error.line(),
            column: error.column(),
            reason: reason_of(&error),
        }),
    }
}

/// Whether `text`, trimmed, is exactly one `{{placeholder}}`.
fn is_one_placeholder(text: &str) -> bool {
    let trimmed = text.trim();
    let offset = text.len() - text.trim_start().len();
    matches!(
        spans(text, &ScopeStack::new()).as_slice(),
        [span] if span.range == (offset..offset + trimmed.len())
    )
}

/// The JSON kind of `value`, with its article, for an error message.
fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

/// `text` with each `{{placeholder}}` overwritten in place by `0` and spaces: the same
/// byte length, so offsets into the masked text are offsets into `text`.
fn mask_placeholders(text: &str) -> String {
    let mut masked = text.to_string();
    for span in spans(text, &ScopeStack::new()).into_iter().rev() {
        let filler = format!("0{}", " ".repeat(span.range.len().saturating_sub(1)));
        masked.replace_range(span.range, &filler);
    }
    masked
}

/// Why a recorded GraphQL send cannot be read back as a [`GraphQlRequest`]
/// ([`from_http_request`]). The message is fixed text: it never quotes the body.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphQlRestoreError {
    /// The request has no raw JSON object body `{query, variables, operationName}`.
    #[error("its body is not a GraphQL JSON body")]
    NotGraphQlBody,
    /// The body is not JSON — cut short, or never JSON.
    #[error("its body is not complete JSON")]
    NotJson,
    /// The body is JSON but has no `query` text.
    #[error("its body has no GraphQL query")]
    NoQuery,
}

/// The [`GraphQlRequest`] that [`to_http_request`] built `request` from — what History
/// keeps of a GraphQL send, read back: the query, the variables as typed less
/// their surrounding whitespace (`{{placeholders}}` and all — [`to_http_request`] trims
/// them) and the operation name, with the URL, headers, auth and settings. The id and
/// name are `request`'s.
///
/// The result is only returned when [`to_http_request`] would write exactly the stored
/// `POST` body for it, so a body this reading would get wrong — a duplicate key, a
/// placeholder running across two fields — is refused rather than reopened altered.
///
/// # Errors
///
/// [`GraphQlRestoreError`] when the body is not the `{query, variables, operationName}`
/// object [`to_http_request`] writes.
pub fn from_http_request(request: &HttpRequest) -> Result<GraphQlRequest, GraphQlRestoreError> {
    let Body::Raw { text, .. } = &request.body else {
        return Err(GraphQlRestoreError::NotGraphQlBody);
    };
    if request.method != Method::Post {
        return Err(GraphQlRestoreError::NotGraphQlBody);
    }
    // The masking lets a `{{placeholder}}` standing for a variable's value parse; each
    // field's text is then cut from the body as written, at the same offsets, because a
    // placeholder inside the query is text and the variables come back as typed.
    let masked = mask_placeholders(text);
    let fields: BTreeMap<String, &RawValue> = match serde_json::from_str(&masked) {
        Ok(fields) => fields,
        Err(error) if error.classify() == serde_json::error::Category::Data => {
            return Err(GraphQlRestoreError::NotGraphQlBody);
        }
        Err(_) => return Err(GraphQlRestoreError::NotJson),
    };
    let placeholders = spans(text, &ScopeStack::new());
    let original = |name: &str| -> Option<&str> {
        let raw = fields.get(name)?.get();
        let start = (raw.as_ptr() as usize).checked_sub(masked.as_ptr() as usize)?;
        let mut end = start + raw.len();
        // A value that is one whole `{{placeholder}}` parsed as its mask's `0`: the cut
        // runs on to the end of the placeholder it stopped inside.
        if let Some(span) = placeholders
            .iter()
            .find(|span| span.range.start < end && end < span.range.end)
        {
            end = span.range.end;
        }
        text.get(start..end)
    };
    let query = original("query")
        .and_then(|literal| serde_json::from_str::<String>(literal).ok())
        .ok_or(GraphQlRestoreError::NoQuery)?;
    let variables = original("variables").unwrap_or_default().to_string();
    let operation_name = match original("operationName") {
        Some(literal) => serde_json::from_str::<Option<String>>(literal)
            .map_err(|_| GraphQlRestoreError::NotGraphQlBody)?,
        None => None,
    };
    if envelope(&query, &variables, operation_name.as_deref()) != *text {
        return Err(GraphQlRestoreError::NotGraphQlBody);
    }
    Ok(GraphQlRequest {
        id: request.id,
        name: request.name.clone(),
        url: request.url.clone(),
        headers: request.headers.clone(),
        auth: request.auth.clone(),
        query,
        variables,
        operation_name,
        settings: request.settings.clone(),
        extra: BTreeMap::new(),
    })
}

/// serde_json's message without its own " at line L column C" suffix, which the
/// [`GraphQlError`] message states once already.
fn reason_of(error: &serde_json::Error) -> String {
    let message = error.to_string();
    let suffix = format!(" at line {} column {}", error.line(), error.column());
    message
        .strip_suffix(&suffix)
        .unwrap_or(&message)
        .to_string()
}

/// The names of the named operations in `document`, in document order — what the
/// operation-name picker lists (REQ-GQL-01). Anonymous operations, fragments and
/// anything inside a selection set, an argument list, a string or a comment are not
/// operations and are skipped.
pub fn operation_names(document: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut tokens = Tokens::new(document);
    let mut depth = 0usize;
    let mut state = Definition::Expecting;
    while let Some(token) = tokens.next() {
        match token {
            Token::Open => {
                if depth == 0 {
                    state = Definition::Inside;
                }
                depth += 1;
            }
            Token::Close => {
                depth = depth.saturating_sub(1);
                // A top-level selection set closing ends the definition; a closing
                // argument list (`query Q($a: Int)`) does not, but the selection set
                // that follows it does.
                if depth == 0 && tokens.closed_brace {
                    state = Definition::Expecting;
                }
            }
            Token::Name(name) if depth == 0 => {
                state = match state {
                    Definition::Expecting
                        if matches!(name, "query" | "mutation" | "subscription") =>
                    {
                        Definition::AwaitingName
                    }
                    Definition::AwaitingName => {
                        names.push(name.to_string());
                        Definition::Inside
                    }
                    _ => Definition::Inside,
                };
            }
            Token::Name(_) | Token::Other => {
                if depth == 0 && state == Definition::AwaitingName {
                    state = Definition::Inside;
                }
            }
        }
    }
    names
}

/// Where the scanner is between top-level definitions.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Definition {
    /// The next top-level name starts a definition.
    Expecting,
    /// An operation keyword was read; a name here is the operation's name.
    AwaitingName,
    /// Inside a definition that has not closed its selection set yet.
    Inside,
}

/// One lexical token of a GraphQL document, as far as [`operation_names`] and
/// `graphql_assist`'s token walk care.
pub(crate) enum Token<'a> {
    Name(&'a str),
    /// `{` or `(`.
    Open,
    /// `}` or `)`.
    Close,
    /// Any other punctuation, number or string.
    Other,
}

/// A GraphQL lexer that skips whitespace, commas, `#` comments and string values
/// (`"…"` with escapes, and `"""…"""` block strings).
pub(crate) struct Tokens<'a> {
    text: &'a str,
    pub(crate) position: usize,
    /// Whether the last [`Token::Close`] was a `}` rather than a `)`.
    closed_brace: bool,
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            text,
            position: 0,
            closed_brace: false,
        }
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.position..).unwrap_or("")
    }

    /// Advance past a string value that starts at the current position.
    fn skip_string(&mut self) {
        if self.rest().starts_with("\"\"\"") {
            let body = self.position + 3;
            let mut cursor = body;
            loop {
                let Some(found) = self.text.get(cursor..).and_then(|rest| rest.find("\"\"\""))
                else {
                    self.position = self.text.len();
                    return;
                };
                let at = cursor + found;
                // `\"""` is an escaped triple quote inside a block string.
                if self
                    .text
                    .get(..at)
                    .is_some_and(|before| before.ends_with('\\'))
                {
                    cursor = at + 3;
                    continue;
                }
                self.position = at + 3;
                return;
            }
        }
        let mut escaped = false;
        for (offset, character) in self.rest().char_indices().skip(1) {
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                // A line break ends an unterminated string, as the GraphQL lexer does.
                '"' | '\n' | '\r' => {
                    self.position += offset + character.len_utf8();
                    return;
                }
                _ => {}
            }
        }
        self.position = self.text.len();
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let character = self.rest().chars().next()?;
            match character {
                '#' => {
                    let line_end = self.rest().find(['\n', '\r']).unwrap_or(self.rest().len());
                    self.position += line_end;
                }
                '"' => {
                    self.skip_string();
                    return Some(Token::Other);
                }
                '{' | '(' => {
                    self.position += 1;
                    return Some(Token::Open);
                }
                '}' | ')' => {
                    self.position += 1;
                    self.closed_brace = character == '}';
                    return Some(Token::Close);
                }
                _ if character == '_' || character.is_ascii_alphabetic() => {
                    let rest = self.rest();
                    let length = rest
                        .find(|c: char| c != '_' && !c.is_ascii_alphanumeric())
                        .unwrap_or(rest.len());
                    self.position += length;
                    return rest.get(..length).map(Token::Name);
                }
                _ if character.is_whitespace() || character == ',' || character == '\u{feff}' => {
                    self.position += character.len_utf8();
                }
                _ => {
                    self.position += character.len_utf8();
                    return Some(Token::Other);
                }
            }
        }
    }
}
