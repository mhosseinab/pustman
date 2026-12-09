//! A failed send replaces the response it follows: Save body and Copy body have no body
//! to act on while the failure is shown, rather than the replaced response's bytes.

use gpui::{Focusable as _, TestAppContext};
use http_engine::{Response, ResponseBody, TransportError};
use pustman_actions::response::SaveBody;
use ui::test_support::{draw_window, init_test};

use crate::ResponseView;

#[gpui::test]
fn test_save_body_after_a_failure_does_not_offer_the_previous_response_body(
    cx: &mut TestAppContext,
) {
    cx.update(init_test);
    let (view, cx) = cx.add_window_view(|_, cx| ResponseView::new(cx));
    view.update(cx, |view, cx| {
        view.set_response(
            Response::new(200, "OK", ResponseBody::Bytes(b"previous body".to_vec())),
            cx,
        );
        view.set_error(
            TransportError::Dns {
                host: String::from("api.example.test"),
            },
            cx,
        );
    });
    assert!(
        view.read_with(cx, |view, _| view.response().is_none()),
        "the failure holds no response"
    );
    let focus_handle = view.read_with(cx, |view, cx| view.focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus_handle, cx));
    draw_window(cx);

    cx.dispatch_action(SaveBody);
    cx.run_until_parked();

    assert!(
        !cx.did_prompt_for_new_path(),
        "no save dialog opens for a body the failure replaced"
    );
}
