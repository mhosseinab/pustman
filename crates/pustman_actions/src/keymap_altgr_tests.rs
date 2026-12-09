use super::{KeymapPlatform, parse_keymap_entries};
use gpui::{Keystroke, OperatingSystem};

/// Ctrl-Alt is AltGr on many Linux and Windows layouts (Polish, German, …), so a
/// Ctrl-Alt binding on a printable key swallows a character people type.
#[test]
fn test_no_linux_or_windows_binding_uses_ctrl_alt_with_a_printable_key() {
    for (platform, os) in [
        (KeymapPlatform::Linux, OperatingSystem::Linux),
        (KeymapPlatform::Windows, OperatingSystem::Windows),
    ] {
        let entries = parse_keymap_entries(platform.json())
            .unwrap_or_else(|problem| panic!("{platform:?} keymap must parse: {problem}"));
        for entry in entries {
            for keystroke in entry.keystroke.split_whitespace() {
                let Ok(parsed) = Keystroke::parse_with_os(keystroke, os) else {
                    panic!("{platform:?} keystroke {keystroke:?} must parse");
                };
                let printable = parsed.key.chars().count() == 1;
                assert!(
                    !(parsed.modifiers.control && parsed.modifiers.alt && printable),
                    "{platform:?} binds {keystroke} to {}: Ctrl-Alt is AltGr on many layouts",
                    entry.action
                );
            }
        }
    }
}
