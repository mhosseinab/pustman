use super::{KeymapPlatform, parse_keymap_entries};

#[test]
fn test_every_platform_binds_open_recent_in_the_workspace() {
    for platform in KeymapPlatform::ALL {
        let entries = parse_keymap_entries(platform.json())
            .unwrap_or_else(|problem| panic!("{platform:?} keymap must parse: {problem}"));
        let expected = match platform {
            KeymapPlatform::Macos => "cmd-alt-o",
            KeymapPlatform::Linux | KeymapPlatform::Windows => "ctrl-shift-o",
        };
        assert!(
            entries
                .iter()
                .any(|entry| entry.action == "workspace::OpenRecent"
                    && entry.context == "Workspace"
                    && entry.keystroke == expected),
            "{platform:?} binds {expected} to workspace::OpenRecent"
        );
    }
}
