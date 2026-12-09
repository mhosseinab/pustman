use serde::Serialize;

use super::{HTTP_DRAFT_FIELD, wrap, wrap_marked};
use crate::workspace_connect::KeptUnbound;

/// A draft whose serialization always fails, as a map with a non-string key does.
struct Unserializable;

impl Serialize for Unserializable {
    fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("refused"))
    }
}

#[test]
fn test_a_bound_draft_that_cannot_be_serialized_saves_no_draft() {
    assert_eq!(
        wrap(HTTP_DRAFT_FIELD, &Unserializable, Some("workspace-key")),
        None
    );
    assert_eq!(
        wrap_marked(
            HTTP_DRAFT_FIELD,
            &Unserializable,
            None,
            Some(KeptUnbound::OtherFolder)
        ),
        None
    );
}
