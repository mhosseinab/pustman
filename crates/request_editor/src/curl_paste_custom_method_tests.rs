//! A cURL command pasted into the custom method field is that field's text, never an
//! import of the whole request.

use gpui::{ClipboardItem, OperatingSystem, TestAppContext};
use ui::test_support::{draw_window, init_test};

use crate::RequestEditor;

#[gpui::test]
fn test_pasting_curl_into_the_custom_method_field_imports_nothing(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        let problems = pustman_actions::load_default_keymap(cx);
        assert!(
            problems.is_empty(),
            "the default keymap binds: {problems:?}"
        );
    });
    let mut request = crate::new_request::fresh_request();
    request.url = String::from("https://example.com/keep");
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    cx.update(|window, _cx| window.activate_window());
    draw_window(cx);
    cx.update(|window, cx| {
        let url_bar = editor.read(cx).url_bar().clone();
        url_bar.update(cx, |bar, cx| bar.begin_custom_method(window, cx));
    });
    draw_window(cx);

    cx.write_to_clipboard(ClipboardItem::new_string(String::from(
        "curl -X POST 'https://api.example.com/users'",
    )));
    let mac = cx.read(|cx| cx.platform_info().os) == OperatingSystem::Mac;
    cx.simulate_keystrokes(if mac { "cmd-v" } else { "ctrl-v" });
    cx.run_until_parked();
    draw_window(cx);

    assert_eq!(
        cx.read(|cx| editor.read(cx).draft().url.clone()),
        "https://example.com/keep",
        "the request is not replaced"
    );
    assert!(
        cx.read(|cx| editor
            .read(cx)
            .url_bar()
            .read(cx)
            .url_input()
            .read(cx)
            .text())
            == "https://example.com/keep",
        "the URL field keeps its text"
    );
}
