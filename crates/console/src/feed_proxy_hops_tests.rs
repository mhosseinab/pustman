//! The Console's proxy notice speaks for every hop of a redirect chain, not only the
//! first: a redirect across a `NO_PROXY` boundary changes the route (REQ-HTTP-11).

use api_model::{Method, ProxyMode, ProxyScheme};
use http_engine::{
    RedirectHop, RequestBody, ResolvedRequest, Response, ResponseBody, SendSettings,
};
use url::Url;

use super::proxy_notice;

const PROXY: &str = "http://proxy.example:3128";

fn request(url: &str) -> ResolvedRequest {
    let mut settings = SendSettings::default();
    settings.network.proxy.mode = ProxyMode::Manual {
        scheme: ProxyScheme::Http,
        host: "proxy.example".to_string(),
        port: 3128,
        auth_secret: None,
    };
    settings.network.proxy.no_proxy = vec!["internal.example".to_string()];
    ResolvedRequest::new(Method::Get, url, Vec::new(), RequestBody::None, settings)
        .expect("a request")
}

fn hop(from: &str, to: &str) -> RedirectHop {
    RedirectHop {
        method: Method::Get,
        url: Url::parse(from).expect("a URL"),
        status: 302,
        headers: Vec::new(),
        location: Some(Url::parse(to).expect("a URL")),
        timing: None,
    }
}

fn response(redirects: Vec<RedirectHop>) -> Response {
    let mut response = Response::new(200, "OK", ResponseBody::Bytes(Vec::new()));
    response.redirects = redirects;
    response
}

#[test]
fn test_a_send_whose_every_hop_used_the_proxy_names_it_plainly() {
    let notice = proxy_notice(
        &request("http://api.example/start"),
        &response(vec![hop(
            "http://api.example/start",
            "http://api.example/end",
        )]),
    );
    assert_eq!(notice, Some(format!("Sent through the proxy at {PROXY}.")));
}

#[test]
fn test_a_redirect_into_a_no_proxy_host_says_only_some_hops_used_the_proxy() {
    let notice = proxy_notice(
        &request("http://api.example/start"),
        &response(vec![hop(
            "http://api.example/start",
            "http://internal.example/end",
        )]),
    )
    .expect("the first hop used the proxy");
    assert!(notice.contains(PROXY), "{notice}");
    assert!(notice.contains("1 of the 2"), "{notice}");
}

#[test]
fn test_a_redirect_out_of_a_no_proxy_host_is_still_noticed() {
    let notice = proxy_notice(
        &request("http://internal.example/start"),
        &response(vec![hop(
            "http://internal.example/start",
            "http://api.example/end",
        )]),
    )
    .expect("the last hop used the proxy");
    assert!(notice.contains("1 of the 2"), "{notice}");
}

#[test]
fn test_a_chain_that_never_used_the_proxy_has_no_notice() {
    let notice = proxy_notice(
        &request("http://internal.example/start"),
        &response(vec![hop(
            "http://internal.example/start",
            "http://internal.example/end",
        )]),
    );
    assert_eq!(notice, None);
}
