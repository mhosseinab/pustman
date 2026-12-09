use std::collections::BTreeMap;

use api_model::{Auth, Body, HttpRequest, ItemId, Method, RequestSettings};

use super::RequestTarget;

fn request(settings: Option<RequestSettings>) -> HttpRequest {
    HttpRequest {
        id: ItemId::new(),
        name: "Orders".to_string(),
        method: Method::Get,
        url: "{{base_url}}/orders".to_string(),
        params: Vec::new(),
        path_variables: Vec::new(),
        headers: Vec::new(),
        body: Body::None,
        auth: Auth::None,
        settings,
        examples: Vec::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn test_an_empty_settings_block_targets_the_same_request_as_none() {
    assert!(
        RequestTarget::of(&request(Some(RequestSettings::default())))
            == RequestTarget::of(&request(None))
    );
}

#[test]
fn test_a_settings_block_that_overrides_something_is_a_different_target() {
    let settings = RequestSettings {
        verify_tls: Some(false),
        ..RequestSettings::default()
    };

    assert!(RequestTarget::of(&request(Some(settings))) != RequestTarget::of(&request(None)));
}
