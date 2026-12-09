//! The jar's management calls find a cookie the way [`CookieJar::list`] shows it: by a
//! domain in any letter case, and never an expired cookie the dialog did not show
//! (REQ-HTTP-08).

use cookie_store::{CookieExpiration, CookieStore};
use time::{Duration, OffsetDateTime};

use crate::cookies::{CookieEntry, CookieError, CookieJar};

const VALUE: &str = "token-REDACTED-example";

fn entry(domain: &str, name: &str) -> CookieEntry {
    CookieEntry {
        domain: domain.to_owned(),
        path: "/".to_owned(),
        name: name.to_owned(),
        value: VALUE.to_owned(),
        expires: None,
        secure: false,
        http_only: false,
    }
}

/// A jar holding `live` unexpired cookies on `example.com` plus one expired one, as a
/// reload from storage can leave it.
fn jar_with_an_expired_cookie(live: &[&str]) -> CookieJar {
    let mut jar = CookieJar::new();
    for name in live.iter().chain(["stale"].iter()) {
        jar.add(entry("example.com", name)).expect("a valid cookie");
    }
    let cookies = jar.cookies().cloned().map(|mut cookie| {
        if cookie.name() == "stale" {
            cookie.expires = CookieExpiration::from(OffsetDateTime::now_utc() - Duration::days(1));
        }
        Ok::<_, std::convert::Infallible>(cookie)
    });
    let store = CookieStore::from_cookies(cookies, true).expect("infallible");
    CookieJar::from_store(store)
}

#[test]
fn test_a_domain_typed_in_another_case_finds_the_cookie() {
    let mut jar = CookieJar::new();
    jar.add(entry("Example.COM", "sid"))
        .expect("a valid cookie");
    jar.add(entry("example.com", "theme"))
        .expect("a valid cookie");

    jar.edit("EXAMPLE.com", "/", "sid", entry("example.com", "sid"))
        .expect("edit finds the cookie");
    jar.delete("Example.Com", "/", "sid")
        .expect("delete finds the cookie");
    assert_eq!(jar.clear_domain(" EXAMPLE.COM "), 1);
    assert_eq!(jar.list(), Vec::new());
}

#[test]
fn test_clear_domain_counts_only_the_cookies_the_dialog_showed() {
    let mut jar = jar_with_an_expired_cookie(&["sid", "theme"]);
    assert_eq!(jar.list().len(), 2);

    assert_eq!(jar.clear_domain("example.com"), 2);
    assert_eq!(jar.list(), Vec::new());
}

#[test]
fn test_an_expired_cookie_is_unknown_to_edit_and_delete() {
    let mut jar = jar_with_an_expired_cookie(&["sid"]);

    assert!(matches!(
        jar.edit("example.com", "/", "stale", entry("example.com", "stale")),
        Err(CookieError::UnknownCookie { .. })
    ));
    assert!(matches!(
        jar.delete("example.com", "/", "stale"),
        Err(CookieError::UnknownCookie { .. })
    ));
    assert_eq!(jar.list().len(), 1);
}
