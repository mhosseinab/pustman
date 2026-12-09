//! The `{{name}}` placeholder syntax, shared by [`crate::resolve`] and [`crate::spans`].

use std::ops::Range;

/// One `{{name}}` placeholder in a template.
pub(crate) struct Placeholder<'a> {
    /// The name between the braces, verbatim: `api_key`, or `$guid` for a dynamic
    /// variable.
    pub(crate) name: &'a str,
    /// Byte range of the whole `{{name}}` token, braces included.
    pub(crate) range: Range<usize>,
}

/// Every placeholder of `text`, left to right.
///
/// A name is the text between a `{{` and the `}}` that follows it; it must be non-empty
/// and hold no braces, so `{{a{{b}}` holds only `{{b}}`. Text that has no name to
/// resolve — an unbalanced `{{`, an empty `{{}}` — stays ordinary text.
pub(crate) fn placeholders(text: &str) -> Vec<Placeholder<'_>> {
    let mut found = Vec::new();
    let mut cursor = 0;
    while let Some(open_offset) = text[cursor..].find("{{") {
        let open = cursor + open_offset;
        let name_start = open + 2;
        let Some(close_offset) = text[name_start..].find("}}") else {
            break;
        };
        let close = name_start + close_offset;
        let name = &text[name_start..close];
        if name.is_empty() || name.contains(['{', '}']) {
            // Resuming one byte past the opening brace keeps the rest of the text in
            // play, the `{{x}}` inside `{{{x}}}` included.
            cursor = open + 1;
            continue;
        }
        found.push(Placeholder {
            name,
            range: open..close + 2,
        });
        cursor = close + 2;
    }
    found
}

/// The name `text` refers to when, trimmed, it is exactly one `{{name}}` placeholder and
/// nothing else — a value that is a reference holds no secret of its own. Anything with
/// literal text around or between placeholders (`abc{{x}}`, `{{a}}{{b}}`) is `None`.
pub fn single_reference(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    match placeholders(trimmed).as_slice() {
        [only] if only.range == (0..trimmed.len()) => Some(only.name),
        _ => None,
    }
}

/// Whether `text` is exactly one `{{name}}` reference ([`single_reference`]).
pub fn is_single_reference(text: &str) -> bool {
    single_reference(text).is_some()
}

/// Whether a masked credential field may show `text` in clear: exactly one
/// `{{name}}` reference whose name is made only of `[A-Za-z0-9_.-$]` — the shape a
/// variable name takes. A "name" with spaces or other punctuation (`{{p@ss w0rd}}`)
/// looks like a typed-in value wearing braces, and stays masked.
pub fn is_unmaskable_reference(text: &str) -> bool {
    single_reference(text).is_some_and(|name| {
        name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-' | '$')
        })
    })
}

/// `text` with each `{{placeholder}}` overwritten in place by a same-length GraphQL
/// variable reference `$___…`, so a GraphQL parser reads it and its offsets still point
/// into `text`.
///
/// A `{{x}}` is at least five bytes and `$____` is a valid name. A variable reference is
/// valid in value position, where placeholders belong, and stays a plain run of
/// characters inside a string literal.
pub fn as_graphql_variables(text: &str) -> String {
    let mut checked = String::with_capacity(text.len());
    let mut cursor = 0;
    for placeholder in placeholders(text) {
        let range = placeholder.range;
        checked.push_str(text.get(cursor..range.start).unwrap_or(""));
        checked.push('$');
        checked.extend(std::iter::repeat_n('_', range.len().saturating_sub(1)));
        cursor = range.end;
    }
    checked.push_str(text.get(cursor..).unwrap_or(""));
    checked
}

#[cfg(test)]
#[path = "template_graphql_variables_tests.rs"]
mod graphql_variables_tests;

#[cfg(test)]
#[path = "template_single_reference_tests.rs"]
mod single_reference_tests;

#[cfg(test)]
#[path = "template_brace_tests.rs"]
mod brace_tests;
