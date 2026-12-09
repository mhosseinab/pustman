//! A Beautify started under one raw language does not land after the user picks
//! another.

use std::collections::BTreeMap;

use api_model::{Body, RawLanguage};
use gpui::TestAppContext;
use ui::test_support::{draw_window, init_test};

use crate::RequestEditor;

#[gpui::test]
fn test_switching_language_cancels_a_beautify_in_flight(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
    });
    let compact = String::from("{\"a\":1}");
    let mut request = crate::new_request::fresh_request();
    request.body = Body::Raw {
        language: RawLanguage::Json,
        text: compact.clone(),
        extra: BTreeMap::new(),
    };
    let (editor, cx) = cx.add_window_view(|window, cx| RequestEditor::new(request, window, cx));
    draw_window(cx);
    let body = cx.read(|cx| editor.read(cx).body_tab().clone());

    body.update(cx, |tab, cx| {
        tab.beautify(cx);
        tab.set_raw_language(RawLanguage::Text, cx);
    });
    cx.run_until_parked();

    let text = cx.read(|cx| body.read(cx).raw_text_area().read(cx).text());
    assert_eq!(text, compact, "the JSON format never lands under Text");
}
