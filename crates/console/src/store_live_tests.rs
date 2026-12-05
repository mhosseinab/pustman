//! A live entry is updated in place by its id, and an id whose entry left the
//! buffer (cleared, or dropped by the cap) updates nothing.

use gpui::TestAppContext;

use crate::{ConsoleEntry, ConsoleLevel, ConsoleStore};

fn entry(url: &str) -> ConsoleEntry {
    ConsoleEntry {
        level: ConsoleLevel::Info,
        protocol: "websocket".to_string(),
        method: None,
        url: url.to_string(),
        status: None,
        time: None,
        size: None,
        raw_request: String::new(),
        raw_response: String::new(),
    }
}

fn stored_urls(cx: &gpui::App) -> Vec<String> {
    cx.global::<ConsoleStore>()
        .entries()
        .iter()
        .map(|entry| entry.url.clone())
        .collect()
}

#[gpui::test]
fn test_replacing_a_live_entry_updates_it_in_place(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let init = settings::SettingsStore::init(cx, Some(r#"{"console_max_entries": 2}"#));
        assert_eq!(init, Ok(()));
        crate::init(cx);

        let live = ConsoleStore::push_live(cx, entry("wss://example.test/a")).expect("not paused");
        ConsoleStore::push(cx, entry("https://example.test/b"));
        assert!(ConsoleStore::replace(
            cx,
            live,
            entry("wss://example.test/a2")
        ));
        assert_eq!(
            stored_urls(cx),
            ["wss://example.test/a2", "https://example.test/b"],
            "the live entry keeps its place"
        );

        ConsoleStore::push(cx, entry("https://example.test/c"));
        assert!(
            !ConsoleStore::replace(cx, live, entry("wss://example.test/a3")),
            "an entry the cap dropped is not brought back"
        );
        assert_eq!(
            stored_urls(cx),
            ["https://example.test/b", "https://example.test/c"]
        );

        let live = ConsoleStore::push_live(cx, entry("wss://example.test/d")).expect("not paused");
        ConsoleStore::clear(cx);
        assert!(!ConsoleStore::replace(
            cx,
            live,
            entry("wss://example.test/d2")
        ));
        assert!(
            stored_urls(cx).is_empty(),
            "a cleared Console stays cleared"
        );

        ConsoleStore::set_paused(cx, true);
        assert_eq!(
            ConsoleStore::push_live(cx, entry("wss://example.test/e")),
            None
        );
    });
}
