use super::{KeymapPlatform, parse_keymap_entries};

#[test]
fn every_platform_binds_close_window_in_the_workspace() {
    for platform in KeymapPlatform::ALL {
        let entries = parse_keymap_entries(platform.json())
            .unwrap_or_else(|problem| panic!("{platform:?} keymap must parse: {problem}"));
        let expected = match platform {
            KeymapPlatform::Macos => "cmd-shift-w",
            KeymapPlatform::Linux | KeymapPlatform::Windows => "ctrl-shift-w",
        };
        assert!(
            entries
                .iter()
                .any(|entry| entry.action == "window::CloseWindow"
                    && entry.context == "Workspace"
                    && entry.keystroke == expected),
            "{platform:?} binds {expected} to window::CloseWindow"
        );
    }
}
