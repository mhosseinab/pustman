//! Palette rows spell product names and acronyms the way the product does: camel-case
//! splitting alone turns `NewGraphQlRequest` into "New Graph Ql Request".

use gpui::TestAppContext;

use super::humanize_name;

#[test]
fn test_protocol_actions_read_with_their_product_spelling() {
    let expected = [
        (
            "workspace::NewGraphQlRequest",
            "Workspace: New GraphQL Request",
        ),
        (
            "workspace::NewWebSocketRequest",
            "Workspace: New WebSocket Request",
        ),
        (
            "workspace::NewSocketIoRequest",
            "Workspace: New Socket.IO Request",
        ),
        ("workspace::NewGrpcRequest", "Workspace: New gRPC Request"),
        ("workspace::NewRequest", "Workspace: New Request"),
    ];
    for (action, label) in expected {
        assert_eq!(humanize_name(action), label, "{action}");
    }
}

#[test]
fn test_acronyms_in_request_and_message_log_actions_stay_upper_case() {
    let expected = [
        ("request::FocusUrlBar", "Request: Focus URL Bar"),
        ("request::CopyAsCurl", "Request: Copy As cURL"),
        ("request::PasteCurl", "Request: Paste cURL"),
        ("request::ToggleTlsVerify", "Request: Toggle TLS Verify"),
        ("message_log::FilterJson", "Message Log: Filter JSON"),
        ("auth::RefreshOAuthToken", "Auth: Refresh OAuth Token"),
    ];
    for (action, label) in expected {
        assert_eq!(humanize_name(action), label, "{action}");
    }
}

#[test]
fn test_a_word_that_only_starts_like_a_term_is_left_alone() {
    assert_eq!(
        humanize_name("request::OpenWebsite"),
        "Request: Open Website"
    );
    assert_eq!(humanize_name("request::Curling"), "Request: Curling");
}

/// Every registered action of the namespaces `pustman_actions` declares: none of their
/// palette labels carries a split acronym.
#[gpui::test]
fn test_no_pustman_action_label_splits_a_known_term(cx: &mut TestAppContext) {
    let namespaces = [
        "workspace::",
        "request::",
        "response::",
        "palette::",
        "quick_open::",
        "environment::",
        "history::",
        "console::",
        "message_log::",
        "cookies::",
        "import_export::",
    ];
    let split_spellings = [
        "Graph Ql",
        "Web Socket",
        "Socket Io",
        "Grpc",
        "Curl",
        "Url",
        "Tls",
        "Json",
        "O Auth",
    ];
    let names: Vec<&'static str> = cx.update(|cx| {
        cx.all_action_names()
            .iter()
            .copied()
            .filter(|name| namespaces.iter().any(|prefix| name.starts_with(prefix)))
            .collect()
    });
    assert!(
        names.contains(&"workspace::NewGraphQlRequest"),
        "the registry lists the pustman actions: {names:?}"
    );
    for name in names {
        let label = humanize_name(name);
        let words: Vec<&str> = label.split([' ', ':']).collect();
        for split in split_spellings {
            let split_words: Vec<&str> = split.split(' ').collect();
            assert!(
                !words
                    .windows(split_words.len())
                    .any(|window| window == split_words.as_slice()),
                "{name} reads {label:?}, splitting {split:?}"
            );
        }
    }
}
