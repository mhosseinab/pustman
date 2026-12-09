use gpui::SharedString;

use super::entry_accessible_label;

#[test]
fn an_enabled_entry_is_announced_by_its_label_alone() {
    let label = SharedString::from("Rename");
    let hint = SharedString::from("F2");
    assert_eq!(entry_accessible_label(&label, Some(&hint), false), "Rename");
    assert_eq!(entry_accessible_label(&label, None, false), "Rename");
}

#[test]
fn a_disabled_entry_is_announced_as_unavailable() {
    let label = SharedString::from("New gRPC request");
    assert_eq!(
        entry_accessible_label(&label, None, true),
        "New gRPC request, unavailable"
    );
}

#[test]
fn a_disabled_entry_folds_its_hint_into_the_announcement() {
    let label = SharedString::from("New gRPC request");
    let hint = SharedString::from("Open a workspace first");
    assert_eq!(
        entry_accessible_label(&label, Some(&hint), true),
        "New gRPC request, unavailable: Open a workspace first"
    );
}
