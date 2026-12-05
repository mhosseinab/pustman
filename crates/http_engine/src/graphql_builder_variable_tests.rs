//! `argument_variable`: which `$variable` a query passes to an argument.

use super::{RootKind, SelectionPath, argument_variable};

fn code_of_country() -> SelectionPath {
    SelectionPath {
        root: RootKind::Query,
        fields: vec![String::from("country")],
        argument: Some(String::from("code")),
    }
}

#[test]
fn test_hand_written_variable_name_is_found() {
    let query = "query($c: ID!){country(code:$c){name}}";
    assert_eq!(
        argument_variable(query, &code_of_country()),
        Some(String::from("c"))
    );
}

#[test]
fn test_literal_missing_or_broken_argument_has_no_variable() {
    assert_eq!(
        argument_variable("{country(code: \"BR\"){name}}", &code_of_country()),
        None
    );
    assert_eq!(
        argument_variable("{countries{name}}", &code_of_country()),
        None
    );
    assert_eq!(
        argument_variable("{country(code: ", &code_of_country()),
        None
    );
}
