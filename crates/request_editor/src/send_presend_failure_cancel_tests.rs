//! A send that fails its pre-send check while an earlier send of the same tab is in
//! flight cancels that earlier send at the client too.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use api_model::{Variable, VariableKind};
use gpui::{AppContext, TestAppContext};
use http_engine::{FakeTransport, HttpClient, SendOwner};
use ui::test_support::init_test;
use variables::{ScopeKind, ScopeStack};

use super::set_http_client;
use crate::RequestEditor;

fn variable(key: &str, value: &str) -> Variable {
    Variable {
        key: key.to_string(),
        value: Some(value.to_string()),
        kind: VariableKind::default(),
        enabled: true,
        description: None,
        extra: BTreeMap::new(),
    }
}

#[gpui::test]
fn test_a_presend_failure_cancels_the_tabs_earlier_send_at_the_client(cx: &mut TestAppContext) {
    let transport = FakeTransport::new(cx.executor());
    transport.push_response(Duration::from_secs(5), 200, "slow");
    let client = cx.new(|_| HttpClient::new(Arc::new(transport.clone())));
    cx.update(init_test);
    cx.update(|cx| {
        text_input::init(cx);
        crate::init(cx);
        console::init(cx);
        set_http_client(client.clone(), cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        let mut request = crate::new_request::fresh_request();
        request.url = "https://example.test/slow".to_string();
        RequestEditor::new(request, window, cx)
    });

    editor.update(cx, |editor, cx| editor.start_send(cx));
    cx.run_until_parked();
    let owner = SendOwner::from(editor.entity_id());
    assert!(cx.read(|cx| client.read(cx).is_sending_as(owner)));

    editor.update(cx, |editor, cx| {
        let mut scopes = ScopeStack::new();
        scopes.push(
            ScopeKind::Environment,
            vec![variable("a", "{{b}}"), variable("b", "{{a}}")],
        );
        editor.scopes = Arc::new(scopes);
        editor.draft.url = "https://example.test/{{a}}".to_string();
        editor.start_send(cx);
    });
    cx.run_until_parked();

    assert!(
        !cx.read(|cx| client.read(cx).is_sending_as(owner)),
        "the earlier send kept running after the pre-send failure"
    );
    assert!(!cx.read(|cx| editor.read(cx).is_sending()));
}
