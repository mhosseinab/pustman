//! A click on a row whose entry was evicted after the row was drawn expands nothing:
//! it must not expand whatever entry now sits at the drawn index.

use std::time::Duration;

use gpui::TestAppContext;
use ui::test_support::init_test;

use super::ConsolePanel;
use crate::{ConsoleEntry, ConsoleLevel, ConsoleStore};

fn entry(url: &str) -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "http".to_string(),
        method: Some(api_model::Method::Get),
        url: url.to_string(),
        status: Some(200),
        time: Some(Duration::from_millis(12)),
        size: Some(34),
        raw_request: format!("GET {url} HTTP/1.1\r\n\r\n"),
        raw_response: format!("HTTP/1.1 200 OK\r\n\r\n{url}"),
    }
}

#[gpui::test]
async fn test_clicking_a_row_whose_entry_was_evicted_expands_no_other_entry(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        init_test(cx);
        settings::SettingsStore::reload(cx, Some(r#"{"console_max_entries": 2}"#))
            .expect("the cap is a setting the user can change");
        text_input::init(cx);
        crate::init(cx);
    });
    let (panel, cx) = cx.add_window_view(ConsolePanel::new);
    cx.update(|_, cx| {
        ConsoleStore::push(cx, entry("https://api.test/first"));
        ConsoleStore::push(cx, entry("https://api.test/second"));
    });
    cx.run_until_parked();
    // The row drawn at index 0 names the first entry.
    let drawn = cx.read(|cx| cx.global::<ConsoleStore>().id_at(0));

    cx.update(|_, cx| ConsoleStore::push(cx, entry("https://api.test/third")));
    cx.run_until_parked();
    panel.update(cx, |panel, cx| panel.toggle_entry(drawn, cx));

    assert_eq!(
        cx.read(|cx| panel.read_with(cx, |panel, _| panel.expanded)),
        None,
        "the evicted entry's click expands nothing"
    );
}
