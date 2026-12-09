use std::path::Path;

use super::ReservedNames;

#[test]
fn test_a_name_the_listing_shows_is_no_longer_reserved() {
    let mut reserved = ReservedNames::default();
    let root = Path::new("/workspaces/a");
    reserved
        .pending(root, &[])
        .push("New Environment".to_string());

    let pending = reserved.pending(root, &["New Environment".to_string()]);

    assert!(pending.is_empty());
}

#[test]
fn test_a_name_reserved_in_one_workspace_does_not_number_another() {
    let mut reserved = ReservedNames::default();
    reserved
        .pending(Path::new("/workspaces/a"), &[])
        .push("New Environment".to_string());

    assert!(reserved.pending(Path::new("/workspaces/b"), &[]).is_empty());
    assert_eq!(
        reserved.pending(Path::new("/workspaces/a"), &[]).as_slice(),
        ["New Environment".to_string()],
        "a name the listing has not shown yet stays reserved"
    );
}
