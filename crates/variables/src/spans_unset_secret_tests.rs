use crate::scope::{ScopeKind, ScopeStack};
use crate::spans::{SpanState, spans};
use crate::test_support::secret;

#[test]
fn an_unset_secret_is_still_highlighted_as_a_secret() {
    // No local value for `api_key`: the secret is declared but its value was never set.
    let mut scopes = ScopeStack::default();
    scopes.push(ScopeKind::Environment, vec![secret("api_key")]);

    let template = "Bearer {{api_key}}";
    let found = spans(template, &scopes);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "api_key");
    assert_eq!(found[0].state, SpanState::Secret);
    assert_eq!(&template[found[0].range.clone()], "{{api_key}}");
}
