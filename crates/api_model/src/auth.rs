//! Authentication kinds and their inheritance (PRD REQ-MODEL-01, REQ-HTTP-06).

use serde::de::Deserializer;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::auth_extended::ExtendedKind;
use crate::postman::{ImportReport, import_auth};
use crate::{
    AwsSigV4Auth, DigestAlgorithm, DigestAuth, JwtBearerAuth, MASK, OAuth1Auth, OAuth2Auth,
    extra_to_map, map_to_extra, object_tag, serialize_tagged, take_field,
};

/// Where an API key is placed on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyLocation {
    Header,
    Query,
}

/// How a request authenticates (PRD §4).
///
/// `Inherit` walks up to the parent folder and then the collection; `None` is an explicit
/// "no auth" that stops the walk; a kind we cannot model is kept raw in `Unsupported` so an
/// export round-trips what an import brought in (REQ-MODEL-02).
#[derive(Clone, Default, PartialEq)]
pub enum Auth {
    /// Take the parent folder's or collection's auth.
    #[default]
    Inherit,
    /// Send no credentials even when a parent has some.
    None,
    Basic {
        username: Option<String>,
        password: Option<String>,
        extra: BTreeMap<String, serde_json::Value>,
    },
    Bearer {
        token: Option<String>,
        extra: BTreeMap<String, serde_json::Value>,
    },
    ApiKey {
        key: Option<String>,
        value: Option<String>,
        location: Option<ApiKeyLocation>,
        extra: BTreeMap<String, serde_json::Value>,
    },
    Digest(DigestAuth),
    OAuth2(OAuth2Auth),
    AwsSigV4(AwsSigV4Auth),
    JwtBearer(JwtBearerAuth),
    OAuth1(OAuth1Auth),
    /// An auth kind we do not model (Hawk, NTLM, ASAP, EdgeGrid, …), preserved
    /// verbatim.
    Unsupported(serde_json::Value),
}

/// A credential as `Debug` prints it: the mask when set, so logs never carry it.
fn masked_option(value: &Option<String>) -> Option<&'static str> {
    value.as_ref().map(|_| crate::redact::MASK)
}

impl std::fmt::Debug for Auth {
    /// The derived shape with every credential masked and `extra` reduced to its keys:
    /// an imported auth keeps unmodelled secrets there.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::Inherit => f.write_str("Inherit"),
            Auth::None => f.write_str("None"),
            Auth::Basic {
                username,
                password,
                extra,
            } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", &masked_option(password))
                .field("extra", &extra.keys().collect::<Vec<_>>())
                .finish(),
            Auth::Bearer { token, extra } => f
                .debug_struct("Bearer")
                .field("token", &masked_option(token))
                .field("extra", &extra.keys().collect::<Vec<_>>())
                .finish(),
            Auth::ApiKey {
                key,
                value,
                location,
                extra,
            } => f
                .debug_struct("ApiKey")
                .field("key", key)
                .field("value", &masked_option(value))
                .field("location", location)
                .field("extra", &extra.keys().collect::<Vec<_>>())
                .finish(),
            Auth::Digest(auth) => f.debug_tuple("Digest").field(auth).finish(),
            Auth::OAuth2(auth) => f.debug_tuple("OAuth2").field(auth).finish(),
            Auth::AwsSigV4(auth) => f.debug_tuple("AwsSigV4").field(auth).finish(),
            Auth::JwtBearer(auth) => f.debug_tuple("JwtBearer").field(auth).finish(),
            Auth::OAuth1(auth) => f.debug_tuple("OAuth1").field(auth).finish(),
            // The raw auth holds the credentials of a kind we do not model: only its
            // type name prints.
            Auth::Unsupported(raw) => f
                .debug_tuple("Unsupported")
                .field(&raw.get("type").and_then(serde_json::Value::as_str))
                .finish(),
        }
    }
}

impl Auth {
    /// Whether this level passes the decision up to its parent.
    pub fn is_inherit(&self) -> bool {
        matches!(self, Auth::Inherit)
    }

    fn kind(&self) -> &'static str {
        match self {
            Auth::Inherit => "inherit",
            Auth::None => "none",
            Auth::Basic { .. } => "basic",
            Auth::Bearer { .. } => "bearer",
            Auth::ApiKey { .. } => "api_key",
            Auth::Digest(_) => "digest",
            Auth::OAuth2(_) => "oauth2",
            Auth::AwsSigV4(_) => "aws_sigv4",
            Auth::JwtBearer(_) => "jwt_bearer",
            Auth::OAuth1(_) => "oauth1",
            Auth::Unsupported(_) => "unsupported",
        }
    }
}

/// The auth a send ends up using once inheritance resolved.
#[derive(Clone, PartialEq)]
pub enum EffectiveAuth {
    None,
    Basic {
        username: Option<String>,
        password: Option<String>,
    },
    Bearer {
        token: Option<String>,
    },
    ApiKey {
        key: Option<String>,
        value: Option<String>,
        location: Option<ApiKeyLocation>,
    },
    /// Digest (RFC 7616): nothing is sent until the server's challenge names the realm,
    /// nonce and qop — the engine answers it with these credentials.
    Digest {
        username: String,
        password: String,
        algorithm: DigestAlgorithm,
    },
    /// AWS Signature Version 4: the engine signs the request as it is sent. `Debug` masks
    /// the secret key and the session token.
    AwsSigV4(AwsSigV4Auth),
    /// JWT Bearer: the engine signs a token from the claims at send time. `Debug` masks
    /// the secret or private key and the claims.
    JwtBearer(JwtBearerAuth),
    /// OAuth 2.0: the engine sends the token stored in the keychain for this request,
    /// refreshing it first when it is about to expire. `token_ref` is always `None` here:
    /// the engine derives the keychain entry from the request id and the grant, never
    /// from a reference a shared workspace file could point elsewhere. `Debug` masks the
    /// client secret and a password grant's password.
    OAuth2(OAuth2Auth),
    /// OAuth 1.0a: the engine signs the request with a fresh nonce and timestamp at send
    /// time. `Debug` masks both secrets.
    OAuth1(OAuth1Auth),
    Unsupported(serde_json::Value),
}

impl std::fmt::Debug for EffectiveAuth {
    /// The derived shape, except that a Digest password prints as the mask: it answers
    /// a challenge the engine may log around, and must never be readable there.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EffectiveAuth::None => f.write_str("None"),
            EffectiveAuth::Basic { username, password } => f
                .debug_struct("Basic")
                .field("username", username)
                .field("password", password)
                .finish(),
            EffectiveAuth::Bearer { token } => {
                f.debug_struct("Bearer").field("token", token).finish()
            }
            EffectiveAuth::ApiKey {
                key,
                value,
                location,
            } => f
                .debug_struct("ApiKey")
                .field("key", key)
                .field("value", value)
                .field("location", location)
                .finish(),
            EffectiveAuth::Digest {
                username,
                password,
                algorithm,
            } => f
                .debug_struct("Digest")
                .field("username", username)
                .field("password", &if password.is_empty() { "" } else { MASK })
                .field("algorithm", algorithm)
                .finish(),
            // The kinds' own `Debug` masks every credential they hold.
            EffectiveAuth::AwsSigV4(aws) => f.debug_tuple("AwsSigV4").field(aws).finish(),
            EffectiveAuth::JwtBearer(jwt) => f.debug_tuple("JwtBearer").field(jwt).finish(),
            EffectiveAuth::OAuth2(oauth2) => f.debug_tuple("OAuth2").field(oauth2).finish(),
            EffectiveAuth::OAuth1(oauth1) => f.debug_tuple("OAuth1").field(oauth1).finish(),
            EffectiveAuth::Unsupported(raw) => f.debug_tuple("Unsupported").field(raw).finish(),
        }
    }
}

/// Which level of the collection tree decided the effective auth. The Auth tab shows this
/// (REQ-MODEL-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthSource {
    Request,
    Folder,
    Collection,
    /// Nothing at any level set auth: no credentials are sent.
    Default,
}

/// Resolve the effective auth by walking `chain` from the request up to the collection.
///
/// `chain[0]` is the request's auth, the last entry is the collection's, and anything between
/// is a folder. `Auth::Inherit` continues the walk, `Auth::None` stops it with no auth, and
/// the first concrete kind wins.
pub fn effective_auth(chain: &[&Auth]) -> (EffectiveAuth, AuthSource) {
    let last = chain.len().saturating_sub(1);
    for (index, auth) in chain.iter().enumerate() {
        let source = if index == 0 {
            AuthSource::Request
        } else if index == last {
            AuthSource::Collection
        } else {
            AuthSource::Folder
        };
        match auth {
            Auth::Inherit => continue,
            Auth::None => return (EffectiveAuth::None, source),
            Auth::Basic {
                username, password, ..
            } => {
                return (
                    EffectiveAuth::Basic {
                        username: username.clone(),
                        password: password.clone(),
                    },
                    source,
                );
            }
            Auth::Bearer { token, .. } => {
                return (
                    EffectiveAuth::Bearer {
                        token: token.clone(),
                    },
                    source,
                );
            }
            Auth::ApiKey {
                key,
                value,
                location,
                ..
            } => {
                return (
                    EffectiveAuth::ApiKey {
                        key: key.clone(),
                        value: value.clone(),
                        location: *location,
                    },
                    source,
                );
            }
            // The challenge supplies realm, nonce and qop (RFC 7616 §3.3): the values a
            // collection stored for them are never sent in its place.
            Auth::Digest(digest) => {
                return (
                    EffectiveAuth::Digest {
                        username: digest.username.clone(),
                        password: digest.password.clone(),
                        algorithm: digest.algorithm,
                    },
                    source,
                );
            }
            // The engine signs these at send time from every field, `extra` included: a
            // JWT's custom header and query parameter name live there.
            Auth::AwsSigV4(aws) => return (EffectiveAuth::AwsSigV4(aws.clone()), source),
            Auth::JwtBearer(jwt) => return (EffectiveAuth::JwtBearer(jwt.clone()), source),
            // A `token_ref` read from a workspace file is untrusted (it may come from a
            // teammate's commit): it is dropped here, so nothing downstream can follow it
            // to another keychain entry.
            Auth::OAuth2(oauth2) => {
                let mut oauth2 = oauth2.clone();
                oauth2.token_ref = None;
                return (EffectiveAuth::OAuth2(oauth2), source);
            }
            // Until the engine signs OAuth 1.0 it sees exactly what it saw when the kind
            // was kept raw: the Postman object.
            Auth::OAuth1(oauth1) => return (EffectiveAuth::OAuth1(oauth1.clone()), source),
            Auth::Unsupported(raw) => return (EffectiveAuth::Unsupported(raw.clone()), source),
        }
    }
    (EffectiveAuth::None, AuthSource::Default)
}

impl Serialize for Auth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serde_json::Map::new();
        match self {
            Auth::Inherit | Auth::None => {}
            Auth::Basic {
                username,
                password,
                extra,
            } => {
                fields = extra_to_map(extra);
                insert_optional::<S>(&mut fields, "username", username)?;
                insert_optional::<S>(&mut fields, "password", password)?;
            }
            Auth::Bearer { token, extra } => {
                fields = extra_to_map(extra);
                insert_optional::<S>(&mut fields, "token", token)?;
            }
            Auth::ApiKey {
                key,
                value,
                location,
                extra,
            } => {
                fields = extra_to_map(extra);
                insert_optional::<S>(&mut fields, "key", key)?;
                insert_optional::<S>(&mut fields, "value", value)?;
                insert_optional::<S>(&mut fields, "location", location)?;
            }
            Auth::Digest(digest) => fields = object_fields::<S, _>(digest)?,
            Auth::OAuth2(oauth2) => fields = object_fields::<S, _>(oauth2)?,
            Auth::AwsSigV4(aws) => fields = object_fields::<S, _>(aws)?,
            Auth::JwtBearer(jwt) => fields = object_fields::<S, _>(jwt)?,
            Auth::OAuth1(oauth1) => fields = object_fields::<S, _>(oauth1)?,
            Auth::Unsupported(raw) => return raw.serialize(serializer),
        }
        serialize_tagged(serializer, "type", self.kind(), fields)
    }
}

impl<'de> Deserialize<'de> for Auth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(parse_auth(serde_json::Value::deserialize(deserializer)?))
    }
}

/// Decode one auth object. Anything unrecognized is kept raw so export preserves it.
fn parse_auth(value: serde_json::Value) -> Auth {
    let Some(tag) = object_tag(&value, "type") else {
        return Auth::Unsupported(value);
    };
    let Some(object) = value.as_object() else {
        return Auth::Unsupported(value);
    };

    // `inherit` and `none` carry no fields, so an object holding anything else is not that shape.
    let is_bare = object.len() == 1;
    match tag {
        "inherit" if is_bare => return Auth::Inherit,
        "none" if is_bare => return Auth::None,
        _ => {}
    }

    // A workspace saved before these kinds were modelled kept an imported Postman auth raw,
    // its fields still in the Postman group (`"digest": [...]`): map it as an import would.
    // Only an object holding nothing but the tag and its group is that legacy shape: a
    // current `digest`/`oauth2` auth whose `extra` happens to hold a key named like its
    // tag keeps its own fields (and an OAuth 2.0 auth its stored-token reference).
    let is_legacy_group =
        object.contains_key(tag) && object.keys().all(|key| key == "type" || key == tag);
    if matches!(tag, "digest" | "oauth2" | "awsv4" | "jwt") && is_legacy_group {
        return import_auth(&value, "auth", &mut ImportReport::default());
    }
    // An `oauth1` auth saved while the kind was kept raw holds its Postman group: it stays
    // raw, as it was saved, rather than being reinterpreted on load.
    if tag == "oauth1" && object.contains_key(tag) {
        return Auth::Unsupported(value);
    }

    let mut fields = object.clone();
    fields.remove("type");
    let parsed = match tag {
        "basic" => read_basic(fields),
        "bearer" => read_bearer(fields),
        "api_key" => read_api_key(fields),
        "digest" => read_kind(fields).map(Auth::Digest),
        "oauth2" => read_kind(fields).map(Auth::OAuth2),
        "aws_sigv4" => read_kind(fields).map(Auth::AwsSigV4),
        "jwt_bearer" => read_kind(fields).map(Auth::JwtBearer),
        "oauth1" => read_kind(fields).map(Auth::OAuth1),
        _ => None,
    };
    parsed.unwrap_or(Auth::Unsupported(value))
}

fn read_basic(mut fields: serde_json::Map<String, serde_json::Value>) -> Option<Auth> {
    let username = take_field(&mut fields, "username", None).ok()?;
    let password = take_field(&mut fields, "password", None).ok()?;
    Some(Auth::Basic {
        username,
        password,
        extra: map_to_extra(fields),
    })
}

fn read_bearer(mut fields: serde_json::Map<String, serde_json::Value>) -> Option<Auth> {
    let token = take_field(&mut fields, "token", None).ok()?;
    Some(Auth::Bearer {
        token,
        extra: map_to_extra(fields),
    })
}

fn read_api_key(mut fields: serde_json::Map<String, serde_json::Value>) -> Option<Auth> {
    let key = take_field(&mut fields, "key", None).ok()?;
    let value = take_field(&mut fields, "value", None).ok()?;
    let location = take_field(&mut fields, "location", None).ok()?;
    Some(Auth::ApiKey {
        key,
        value,
        location,
        extra: map_to_extra(fields),
    })
}

/// Decode one of the extended kinds; a field of the wrong shape keeps the whole auth raw.
fn read_kind<T: serde::de::DeserializeOwned>(
    fields: serde_json::Map<String, serde_json::Value>,
) -> Option<T> {
    serde_json::from_value(serde_json::Value::Object(fields)).ok()
}

/// An extended kind's fields as the JSON object [`serialize_tagged`] writes under its tag:
/// the typed fields, then each `extra` entry whose key names none of them.
fn object_fields<S, K>(kind: &K) -> Result<serde_json::Map<String, serde_json::Value>, S::Error>
where
    S: Serializer,
    K: ExtendedKind,
{
    let mut fields = match serde_json::to_value(kind).map_err(serde::ser::Error::custom)? {
        serde_json::Value::Object(fields) => fields,
        // Never echo the value: it holds the kind's credentials.
        _ => {
            return Err(serde::ser::Error::custom(
                "an auth kind did not serialize as a JSON object",
            ));
        }
    };
    for (key, value) in kind.extra() {
        if !K::FIELDS.contains(&key.as_str()) {
            fields.insert(key.clone(), value.clone());
        }
    }
    Ok(fields)
}

fn insert_optional<S>(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    name: &str,
    value: &Option<impl Serialize>,
) -> Result<(), S::Error>
where
    S: Serializer,
{
    if let Some(value) = value {
        fields.insert(
            name.to_string(),
            serde_json::to_value(value).map_err(serde::ser::Error::custom)?,
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "auth_debug_redaction_tests.rs"]
mod debug_redaction_tests;

#[cfg(test)]
#[path = "auth_credentials_tests.rs"]
mod credentials_tests;

#[cfg(test)]
#[path = "auth_legacy_group_tests.rs"]
mod legacy_group_tests;
