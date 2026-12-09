//! Which workspace a restored tab belongs to. A tab's draft is saved for restore
//! with no folder (`workspace::Restore`), so after a restart the scope wire could only
//! bind it by the open snapshot holding its request — never an untitled tab, which no
//! snapshot holds, nor a tab whose URL or settings were edited. Such a tab came back
//! with no globals, no environment and no keychain, and kept none after any save: the
//! variable line said every name was undefined, "Use variable" listed nothing and the
//! send left everything unresolved.
//!
//! So a tab the wire bound with the keychain carries that workspace's installation key
//! in its saved draft (`pustman::scope_wiring`'s `workspace_key`: the folder's
//! `pustman.json` id bound to its canonical path on this installation), and comes back
//! under it. The wire binds it again only when the open workspace has that very key —
//! the folder it was bound to, never another folder carrying the same id — exactly the
//! way a History tab binds by the key its row recorded. A tab saved unbound, or
//! saved before this field existed, carries none and keeps the wire's other rules.
//!
//! `Decision:` an unbound HTTP tab's draft stays the bare request document (what every
//! earlier build wrote and restores); a bound one is wrapped as
//! `{"http_draft": <request>, "workspace_key": "<key>"}`. A GraphQL draft is wrapped
//! already (`graphql_editor`'s `graphql_draft`) and takes the same `workspace_key`
//! beside it. The key is no secret — History rows store it too — and lives only in the
//! installation's own local store.
//!
//! A tab the scope wire keeps unbound for a reason — opened from History,
//! or bound to another folder (`workspace_connect`'s `KeptUnbound`) — carries that reason
//! beside its draft too (`kept_unbound`), wrapped the same way, so after a restart it is
//! still never offered a Connect. The marker is read off the wrapper before [`unwrap`]
//! reads the rest, so a wrapper without one is exactly what older builds wrote.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::workspace_connect::KeptUnbound;

/// The field a bound tab's saved draft names its workspace's installation key under.
const WORKSPACE_KEY_FIELD: &str = "workspace_key";

/// The field a kept-unbound tab's saved draft names its reason under.
const KEPT_UNBOUND_FIELD: &str = "kept_unbound";

/// The field a bound HTTP tab's request is wrapped under.
pub(crate) const HTTP_DRAFT_FIELD: &str = "http_draft";

/// `draft` as one JSON document wrapped under `draft_field`, with `workspace_key` beside
/// it when the tab is bound.
pub(crate) fn wrap<T: Serialize>(
    draft_field: &str,
    draft: &T,
    workspace_key: Option<&str>,
) -> Option<String> {
    let draft = match serde_json::to_value(draft) {
        Ok(draft) => draft,
        Err(error) => {
            // Without a draft the tab is restored as a missing item; the log says why.
            // The error names the field that failed, never its value.
            log::error!("the tab's {draft_field} could not be serialized: {error}");
            return None;
        }
    };
    let mut wrapper = Map::new();
    wrapper.insert(String::from(draft_field), draft);
    if let Some(key) = workspace_key {
        wrapper.insert(
            String::from(WORKSPACE_KEY_FIELD),
            Value::String(key.to_string()),
        );
    }
    serde_json::to_string(&wrapper).ok()
}

/// [`wrap`], with `kept_unbound` beside the draft when the tab carries one.
pub(crate) fn wrap_marked<T: Serialize>(
    draft_field: &str,
    draft: &T,
    workspace_key: Option<&str>,
    kept_unbound: Option<KeptUnbound>,
) -> Option<String> {
    let wrapped = wrap(draft_field, draft, workspace_key)?;
    let Some(kept_unbound) = kept_unbound else {
        return Some(wrapped);
    };
    let mut wrapper = serde_json::from_str::<Map<String, Value>>(&wrapped).ok()?;
    wrapper.insert(
        String::from(KEPT_UNBOUND_FIELD),
        Value::String(kept_unbound.as_str().to_string()),
    );
    serde_json::to_string(&wrapper).ok()
}

/// Take the kept-unbound marker off `fields` when they are a wrapper under
/// `draft_field` ([`wrap_marked`]); a bare request document keeps every field it has.
pub(crate) fn take_kept_unbound(
    fields: &mut Map<String, Value>,
    draft_field: &str,
) -> Option<KeptUnbound> {
    if !fields.contains_key(draft_field) {
        return None;
    }
    let marker = fields.remove(KEPT_UNBOUND_FIELD)?;
    // An unknown marker still keeps the tab from a Connect: only the absence of one
    // leaves a tab connectable.
    Some(
        marker
            .as_str()
            .and_then(KeptUnbound::parse)
            .unwrap_or(KeptUnbound::OtherFolder),
    )
}

/// The draft `fields` wrap under `draft_field` and the workspace key beside it, when
/// `fields` is exactly such a wrapper: the draft field, and at most a string key. Any
/// other shape is not this wrapper, and is left to the caller's other readings.
pub(crate) fn unwrap(
    fields: &mut Map<String, Value>,
    draft_field: &str,
) -> Option<(Value, Option<String>)> {
    let workspace_key = match fields.get(WORKSPACE_KEY_FIELD) {
        None => None,
        Some(Value::String(key)) => Some(key.clone()),
        Some(_) => return None,
    };
    let expected = 1 + usize::from(workspace_key.is_some());
    if fields.len() != expected {
        return None;
    }
    let draft = fields.remove(draft_field)?;
    Some((draft, workspace_key))
}

#[cfg(test)]
#[path = "restore_binding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "restore_binding_serialize_tests.rs"]
mod serialize_tests;
