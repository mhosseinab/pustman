use super::{GraphQlFormatError, format_graphql};

#[test]
fn test_a_one_line_query_becomes_one_field_per_line_with_two_space_indent() {
    let formatted = format_graphql(
        "query Product($id: ID!, $n:Int=3){product(id:$id first:$n){id title price{amount currency}}}",
    )
    .expect("formats");
    assert_eq!(
        formatted,
        "query Product($id: ID!, $n: Int = 3) {\n  product(id: $id, first: $n) {\n    id\n    title\n    price {\n      amount\n      currency\n    }\n  }\n}"
    );
}

#[test]
fn test_beautify_is_idempotent() {
    let once = format_graphql("{ a b { c } }").expect("formats");
    assert_eq!(once, "{\n  a\n  b {\n    c\n  }\n}");
    assert_eq!(format_graphql(&once).expect("formats"), once);
}

#[test]
fn test_strings_block_strings_and_comments_are_kept_byte_for_byte() {
    let formatted = format_graphql(
        "# head  comment\nquery Q { a(s: \"x  , y\\\" {\") # tail\n b(d: \"\"\"line1\n   line2 }\"\"\") }",
    )
    .expect("formats");
    assert_eq!(
        formatted,
        "# head  comment\nquery Q {\n  a(s: \"x  , y\\\" {\") # tail\n  b(d: \"\"\"line1\n   line2 }\"\"\")\n}"
    );
}

#[test]
fn test_fragments_spreads_directives_and_input_objects_stay_valid() {
    let formatted = format_graphql(
        "query{user{...F ... on Admin{level} name @include(if:$x)} search(filter:{tags:[\"a\" \"b\"] limit:-1.5e3})}fragment F on User{id}",
    )
    .expect("formats");
    assert_eq!(
        formatted,
        "query {\n  user {\n    ...F\n    ... on Admin {\n      level\n    }\n    name @include(if: $x)\n  }\n  search(filter: {tags: [\"a\", \"b\"], limit: -1.5e3})\n}\n\nfragment F on User {\n  id\n}"
    );
}

#[test]
fn test_unbalanced_or_unterminated_input_is_an_error_not_a_rewrite() {
    assert_eq!(
        format_graphql("query {\n  a {\n}"),
        Err(GraphQlFormatError::Unclosed { open: '{', line: 1 })
    );
    assert_eq!(
        format_graphql("{ a }\n}"),
        Err(GraphQlFormatError::UnexpectedClose {
            found: '}',
            line: 2
        })
    );
    assert_eq!(
        format_graphql("{ a(s: \"oops) }"),
        Err(GraphQlFormatError::UnterminatedString { line: 1 })
    );
}

#[test]
fn test_blank_input_is_left_as_it_is() {
    assert_eq!(format_graphql("  \n").expect("formats"), "  \n");
}
