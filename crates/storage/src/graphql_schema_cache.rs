//! GraphQL schema cache: the raw introspection JSON fetched for an endpoint, keyed
//! by its redacted URL, with the time it was fetched.
//!
//! The raw JSON is stored rather than a parsed model so the model can change without a
//! migration. Entries live in the `kv` table under [`KEY_PREFIX`]; the key never carries
//! credentials — URL userinfo and known secret values (query strings included) are masked
//! with [`api_model::redact_url`] before the key is built.

use crate::{LocalStore, Result, from_millis, to_millis};
use api_model::{SecretValues, redact_url};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Prefix of every schema-cache row in the `kv` table.
pub const KEY_PREFIX: &str = "graphql_schema:";

/// One cached schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedGraphQlSchema {
    /// The redacted URL the schema is keyed by.
    pub url: String,
    /// The introspection response exactly as fetched.
    pub introspection_json: String,
    pub fetched_at: OffsetDateTime,
}

#[derive(Serialize, Deserialize)]
struct StoredEntry {
    fetched_at_ms: i64,
    introspection: String,
}

/// The `kv` key for `url`, with credentials masked.
pub fn graphql_schema_cache_key(url: &str, secrets: &SecretValues) -> String {
    format!("{KEY_PREFIX}{}", redact_url(url, secrets))
}

impl LocalStore {
    /// Access to the GraphQL schema cache.
    pub fn graphql_schemas(&self) -> GraphQlSchemaCacheRepo<'_> {
        GraphQlSchemaCacheRepo { store: self }
    }
}

/// Access to cached GraphQL schemas.
pub struct GraphQlSchemaCacheRepo<'a> {
    store: &'a LocalStore,
}

impl GraphQlSchemaCacheRepo<'_> {
    /// Stores `introspection_json` for `url`, replacing any earlier entry for the same
    /// redacted URL.
    pub fn put(
        &self,
        url: &str,
        secrets: &SecretValues,
        introspection_json: &str,
        fetched_at: OffsetDateTime,
    ) -> Result<()> {
        let entry = StoredEntry {
            fetched_at_ms: to_millis(fetched_at),
            introspection: introspection_json.to_owned(),
        };
        self.store.kv().insert(
            &graphql_schema_cache_key(url, secrets),
            &serde_json::to_string(&entry)?,
        )
    }

    /// The cached schema for `url`, if any.
    pub fn get(&self, url: &str, secrets: &SecretValues) -> Result<Option<CachedGraphQlSchema>> {
        let key = graphql_schema_cache_key(url, secrets);
        let stored: Option<String> = self
            .store
            .connection
            .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let entry: StoredEntry = serde_json::from_slice(stored.as_bytes())?;
        Ok(Some(CachedGraphQlSchema {
            url: key.trim_start_matches(KEY_PREFIX).to_owned(),
            introspection_json: entry.introspection,
            fetched_at: from_millis(entry.fetched_at_ms)?,
        }))
    }

    /// Forgets the cached schema for `url`.
    pub fn delete(&self, url: &str, secrets: &SecretValues) -> Result<()> {
        self.store
            .kv()
            .delete(&graphql_schema_cache_key(url, secrets))
    }
}

#[cfg(test)]
#[path = "graphql_schema_cache_tests.rs"]
mod tests;
