use api_model::Variable;

use crate::scope::{ScopeKind, ScopeStack};
use crate::test_support::variable;

fn disabled(key: &str) -> Variable {
    Variable {
        enabled: false,
        ..variable(key, "fake-value")
    }
}

#[test]
fn test_a_name_only_on_a_disabled_row_reports_that_scope() {
    let mut stack = ScopeStack::new();
    stack.push(ScopeKind::Environment, vec![disabled("token")]);

    assert_eq!(stack.disabled_in("token"), Some(ScopeKind::Environment));
}

#[test]
fn test_a_name_no_scope_holds_is_not_reported_disabled() {
    let mut stack = ScopeStack::new();
    stack.push(ScopeKind::Environment, vec![disabled("token")]);

    assert_eq!(stack.disabled_in("page_size"), None);
}

#[test]
fn test_a_disabled_row_shadowed_by_an_enabled_one_is_not_reported() {
    let mut stack = ScopeStack::new();
    stack.push(ScopeKind::Global, vec![variable("token", "fake-global")]);
    stack.push(ScopeKind::Environment, vec![disabled("token")]);

    assert_eq!(stack.disabled_in("token"), None);
}
