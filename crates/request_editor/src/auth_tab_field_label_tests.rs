//! Auth fields are announced by their row's label, not by the placeholder, which is an
//! example value and disappears once the field has text.

use api_model::{Auth, AwsSigV4Auth, HttpRequest};
use gpui::TestAppContext;
use ui::test_support::init_test;

use super::AuthTab;
use crate::auth_forms::FormFieldId;

#[gpui::test]
fn test_a_sigv4_field_is_announced_by_its_label(cx: &mut TestAppContext) {
    cx.update(init_test);
    cx.update(text_input::init);
    let mut request: HttpRequest = crate::new_request::fresh_request();
    request.auth = Auth::AwsSigV4(AwsSigV4Auth {
        region: "us-east-1".to_string(),
        ..AwsSigV4Auth::default()
    });
    let (tab, cx) = cx.add_window_view(|window, cx| AuthTab::new(&request, window, cx));

    let (region, basic_password) = cx.read(|cx| {
        let tab = tab.read(cx);
        let region = tab.forms.input(FormFieldId::SigV4Region).read(cx);
        let password = tab.basic_password_input.read(cx);
        (
            region.accessible_label().cloned(),
            password.accessible_label().cloned(),
        )
    });

    assert_eq!(region.as_deref(), Some("Region"));
    assert_eq!(basic_password.as_deref(), Some("Password"));
}
