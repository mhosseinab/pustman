//! A note's detail reaches the toast on one line, whatever file text it quotes.

use api_model::ImportProblem;

use super::success_message;

#[test]
fn a_note_detail_with_control_characters_reaches_the_toast_on_one_line() {
    let problems = [ImportProblem {
        path: "values[0]".to_owned(),
        detail: "the key \"api\nkey\u{1b}[31m\" was dropped".to_owned(),
    }];
    let (message, _severity) = success_message("dev", 1, 0, &[], &[], &problems);
    assert!(
        !message.chars().any(char::is_control),
        "the toast is one line of text: {message:?}"
    );
    assert!(
        message.contains("the key \"api key [31m\" was dropped"),
        "{message}"
    );
}
