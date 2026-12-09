use crate::dynamic_values::DynamicValues;
use crate::resolve::{ResolveError, resolve};
use crate::scope::{ScopeKind, ScopeStack};
use crate::test_support::variable;
use api_model::Variable;

/// n0 → n1 → … → n(length-1) → n0.
fn ring(length: usize) -> Vec<Variable> {
    (0..length)
        .map(|index| {
            let next = (index + 1) % length;
            variable(&format!("n{index}"), &format!("{{{{n{next}}}}}"))
        })
        .collect()
}

#[test]
fn test_a_loop_of_ten_names_is_reported_as_a_cycle_not_as_too_deep() {
    let mut scopes = ScopeStack::new();
    scopes.push(ScopeKind::Environment, ring(10));

    let error = resolve("{{n0}}", &scopes, &mut DynamicValues::new()).unwrap_err();

    let mut expected: Vec<String> = (0..10).map(|index| format!("n{index}")).collect();
    expected.push("n0".to_string());
    assert_eq!(error, ResolveError::Cycle(expected));
}

#[test]
fn test_a_loop_of_eleven_names_reaches_the_depth_limit_first() {
    let mut scopes = ScopeStack::new();
    scopes.push(ScopeKind::Environment, ring(11));

    let error = resolve("{{n0}}", &scopes, &mut DynamicValues::new()).unwrap_err();

    assert_eq!(error, ResolveError::TooDeep);
}
