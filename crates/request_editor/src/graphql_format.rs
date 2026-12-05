//! Beautify for a GraphQL document: a small tokenizer-based pretty-printer.
//! Selection sets go one field per line with two-space indent; argument lists, lists
//! and input objects stay inline with `, ` between items; top-level definitions are
//! separated by a blank line. String values, block strings and `#` comments are copied
//! byte for byte — only the whitespace and commas between tokens are rewritten.
//!
//! `Decision:` no GraphQL crate is a workspace dependency, so this is our own
//! printer rather than a new parser dependency; it never validates the schema, only
//! bracket balance and string termination, so a document it accepts keeps its meaning.

/// Why a document could not be formatted. The text is left as it is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphQlFormatError {
    #[error("a string starting on line {line} never ends")]
    UnterminatedString { line: usize },
    #[error("`{found}` on line {line} closes nothing that is open")]
    UnexpectedClose { found: char, line: usize },
    #[error("`{open}` on line {line} is never closed")]
    Unclosed { open: char, line: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind<'a> {
    Name(&'a str),
    /// A number, string or block string: copied verbatim.
    Value(&'a str),
    /// A `#` comment, and whether it began its own line in the source.
    Comment(&'a str, bool),
    Open(char),
    Close(char),
    Spread,
    Punct(char),
}

fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(0, |before| before.matches('\n').count())
        + 1
}

fn tokenize(text: &str) -> Result<Vec<Kind<'_>>, GraphQlFormatError> {
    let mut tokens = Vec::new();
    let mut position = 0;
    let mut newline_since_token = true;
    while let Some(character) = text.get(position..).and_then(|rest| rest.chars().next()) {
        let rest = text.get(position..).unwrap_or("");
        match character {
            '\n' | '\r' => {
                newline_since_token = true;
                position += 1;
                continue;
            }
            _ if character.is_whitespace() || character == ',' || character == '\u{feff}' => {
                position += character.len_utf8();
                continue;
            }
            '#' => {
                let length = rest.find(['\n', '\r']).unwrap_or(rest.len());
                tokens.push(Kind::Comment(
                    rest.get(..length).unwrap_or(rest).trim_end(),
                    newline_since_token,
                ));
                position += length;
            }
            '"' => {
                let length = string_length(rest).ok_or(GraphQlFormatError::UnterminatedString {
                    line: line_of(text, position),
                })?;
                tokens.push(Kind::Value(rest.get(..length).unwrap_or(rest)));
                position += length;
            }
            '{' | '(' | '[' => {
                tokens.push(Kind::Open(character));
                position += 1;
            }
            '}' | ')' | ']' => {
                tokens.push(Kind::Close(character));
                position += 1;
            }
            '.' if rest.starts_with("...") => {
                tokens.push(Kind::Spread);
                position += 3;
            }
            _ if character == '_' || character.is_alphabetic() => {
                let length = rest
                    .find(|c: char| c != '_' && !c.is_alphanumeric())
                    .unwrap_or(rest.len());
                tokens.push(Kind::Name(rest.get(..length).unwrap_or(rest)));
                position += length;
            }
            _ if character == '-' || character.is_ascii_digit() => {
                let mut length = character.len_utf8();
                let mut previous = character;
                for next in rest.chars().skip(1) {
                    let exponent_sign = matches!(next, '+' | '-') && matches!(previous, 'e' | 'E');
                    if next.is_ascii_alphanumeric() || next == '.' || exponent_sign {
                        length += next.len_utf8();
                        previous = next;
                    } else {
                        break;
                    }
                }
                tokens.push(Kind::Value(rest.get(..length).unwrap_or(rest)));
                position += length;
            }
            _ => {
                tokens.push(Kind::Punct(character));
                position += character.len_utf8();
            }
        }
        newline_since_token = false;
    }
    Ok(tokens)
}

/// The byte length of the string value `rest` starts with, or `None` if it never ends.
fn string_length(rest: &str) -> Option<usize> {
    if let Some(body) = rest.strip_prefix("\"\"\"") {
        let mut cursor = 0;
        loop {
            let found = body.get(cursor..)?.find("\"\"\"")?;
            let at = cursor + found;
            if body.get(..at).is_some_and(|before| before.ends_with('\\')) {
                cursor = at + 3;
                continue;
            }
            return Some(3 + at + 3);
        }
    }
    let mut escaped = false;
    for (offset, character) in rest.char_indices().skip(1) {
        match character {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(offset + 1),
            '\n' | '\r' => return None,
            _ => {}
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// A selection set: one item per line, indented.
    Selection,
    /// `(…)`, `[…]` or an input object `{…}`: items inline, comma-separated.
    Inline(char),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Separator {
    None,
    Space,
    Comma,
    Newline,
    Blank,
}

fn ends_value(kind: Kind<'_>) -> bool {
    matches!(
        kind,
        Kind::Name(_) | Kind::Value(_) | Kind::Close(_) | Kind::Punct('!')
    )
}

fn starts_item(kind: Kind<'_>) -> bool {
    matches!(
        kind,
        Kind::Name(_) | Kind::Value(_) | Kind::Spread | Kind::Punct('$') | Kind::Open('[')
    )
}

/// Pretty-print `document`. Whitespace-only input comes back as it is.
pub fn format_graphql(document: &str) -> Result<String, GraphQlFormatError> {
    if document.trim().is_empty() {
        return Ok(document.to_string());
    }
    let tokens = tokenize(document)?;
    check_balance(document, &tokens)?;

    let mut out = String::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut previous: Option<Kind<'_>> = None;
    // The token before `previous` — tells `... on Type` from a field named `on`.
    let mut before_previous: Option<Kind<'_>> = None;
    let mut force: Separator = Separator::None;
    let mut definition_ended = false;

    for token in tokens.iter().copied() {
        let frame = stack.last().copied();
        let indent = stack.iter().filter(|f| **f == Frame::Selection).count();
        let selection_like = matches!(frame, None | Some(Frame::Selection));

        if let Kind::Close(close) = token {
            match stack.pop() {
                Some(Frame::Selection) => {
                    write_separator(&mut out, Separator::Newline, indent.saturating_sub(1));
                    out.push(close);
                    if stack.is_empty() {
                        definition_ended = true;
                    }
                }
                _ => out.push(close),
            }
            before_previous = previous;
            previous = Some(token);
            force = Separator::None;
            continue;
        }

        let type_condition = (previous == Some(Kind::Name("on"))
            && before_previous == Some(Kind::Spread))
            || previous == Some(Kind::Spread);
        let mut separator = match previous {
            None => Separator::None,
            Some(Kind::Open('{')) if selection_like => Separator::Newline,
            Some(previous_kind)
                if ends_value(previous_kind) && starts_item(token) && !type_condition =>
            {
                match frame {
                    Some(Frame::Selection) => Separator::Newline,
                    Some(Frame::Inline(_)) => Separator::Comma,
                    None if definition_ended => Separator::Blank,
                    None => Separator::Space,
                }
            }
            Some(previous_kind) => spacing(previous_kind, token),
        };
        if let Kind::Open('{') = token
            && selection_like
        {
            separator = if definition_ended && frame.is_none() {
                Separator::Blank
            } else if previous.is_some() {
                Separator::Space
            } else {
                Separator::None
            };
        }
        if let Kind::Comment(_, own_line) = token {
            separator = match (own_line, previous) {
                (_, None) => Separator::None,
                (true, _) if frame.is_none() && definition_ended => Separator::Blank,
                (true, _) => Separator::Newline,
                (false, _) => Separator::Space,
            };
        }
        if previous.is_some() {
            separator = separator.max(force);
        }
        write_separator(&mut out, separator, indent);

        match token {
            Kind::Name(text) | Kind::Value(text) | Kind::Comment(text, _) => out.push_str(text),
            Kind::Spread => out.push_str("..."),
            Kind::Punct(character) => out.push(character),
            Kind::Open(open) => {
                out.push(open);
                stack.push(if open == '{' && selection_like {
                    Frame::Selection
                } else {
                    Frame::Inline(open)
                });
            }
            Kind::Close(_) => {}
        }
        force = if matches!(token, Kind::Comment(..)) {
            Separator::Newline
        } else {
            Separator::None
        };
        if !matches!(token, Kind::Comment(..)) {
            definition_ended = false;
        }
        before_previous = previous;
        previous = Some(token);
    }
    Ok(out.trim_end().to_string())
}

/// The space between two tokens that are not separate items.
fn spacing(previous: Kind<'_>, token: Kind<'_>) -> Separator {
    let tight_after = matches!(
        previous,
        Kind::Open(_) | Kind::Punct('$') | Kind::Punct('@')
    ) || (previous == Kind::Spread && token != Kind::Name("on"));
    let tight_before = matches!(token, Kind::Punct(':') | Kind::Punct('!') | Kind::Open('('));
    if tight_after || tight_before {
        Separator::None
    } else {
        Separator::Space
    }
}

fn write_separator(out: &mut String, separator: Separator, indent: usize) {
    match separator {
        Separator::None => {}
        Separator::Space => out.push(' '),
        Separator::Comma => out.push_str(", "),
        Separator::Newline | Separator::Blank => {
            let trimmed = out.trim_end_matches([' ', '\t']).len();
            out.truncate(trimmed);
            out.push('\n');
            if separator == Separator::Blank {
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
        }
    }
}

fn check_balance(document: &str, tokens: &[Kind<'_>]) -> Result<(), GraphQlFormatError> {
    // Line numbers are recomputed by scanning the source for the bracket's n-th
    // occurrence outside strings and comments, which `tokenize` already skipped.
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut bracket_lines = bracket_lines(document).into_iter();
    for token in tokens {
        match token {
            Kind::Open(character) => {
                let line = bracket_lines.next().unwrap_or(0);
                open.push((*character, line));
            }
            Kind::Close(character) => {
                let line = bracket_lines.next().unwrap_or(0);
                let expected = match character {
                    '}' => '{',
                    ')' => '(',
                    _ => '[',
                };
                match open.pop() {
                    Some((opened, _)) if opened == expected => {}
                    _ => {
                        return Err(GraphQlFormatError::UnexpectedClose {
                            found: *character,
                            line,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    match open.pop() {
        Some((open, line)) => Err(GraphQlFormatError::Unclosed { open, line }),
        None => Ok(()),
    }
}

/// The line of every bracket outside strings and comments, in order.
fn bracket_lines(document: &str) -> Vec<usize> {
    let mut lines = Vec::new();
    let mut line = 1;
    let mut position = 0;
    while let Some(character) = document
        .get(position..)
        .and_then(|rest| rest.chars().next())
    {
        let rest = document.get(position..).unwrap_or("");
        match character {
            '\n' => line += 1,
            '#' => {
                position += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            '"' => {
                let length = string_length(rest).unwrap_or(rest.len());
                line += rest.get(..length).map_or(0, |s| s.matches('\n').count());
                position += length;
                continue;
            }
            '{' | '(' | '[' | '}' | ')' | ']' => lines.push(line),
            _ => {}
        }
        position += character.len_utf8();
    }
    lines
}

#[cfg(test)]
#[path = "graphql_format_tests.rs"]
mod tests;
