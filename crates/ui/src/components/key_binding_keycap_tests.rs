use gpui::{Keystroke, OperatingSystem};

use super::{keystroke_keycaps, keystroke_label};

fn caps(keystroke: &str, os: OperatingSystem) -> Vec<String> {
    let keystroke = Keystroke::parse_with_os(keystroke, os).expect("the test keystroke must parse");
    keystroke_keycaps(&keystroke.modifiers, &keystroke.key, os)
}

#[test]
fn test_each_key_of_a_linux_keystroke_is_its_own_keycap() {
    let os = OperatingSystem::Linux;
    assert_eq!(caps("ctrl-t", os), ["Ctrl", "T"]);
    assert_eq!(caps("ctrl-shift-tab", os), ["Ctrl", "Shift", "Tab"]);
    assert_eq!(caps("ctrl-\\", os), ["Ctrl", "\\"]);
    assert_eq!(caps("escape", os), ["Escape"]);
}

#[test]
fn test_a_plus_key_stays_one_keycap() {
    assert_eq!(caps("ctrl-+", OperatingSystem::Linux), ["Ctrl", "+"]);
}

#[test]
fn test_a_mac_keystroke_is_one_symbol_keycap() {
    assert_eq!(caps("cmd-shift-p", OperatingSystem::Mac).len(), 1);
}

#[test]
fn test_the_accessible_label_joins_the_keycaps_with_plus() {
    let os = OperatingSystem::Linux;
    let keystroke = Keystroke::parse_with_os("ctrl-alt-c", os).expect("parses");
    assert_eq!(
        keystroke_label(&keystroke.modifiers, &keystroke.key, os),
        caps("ctrl-alt-c", os).join("+")
    );
}
