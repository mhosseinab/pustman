//! Replacing an export file keeps the mode the user gave it.

use std::os::unix::fs::PermissionsExt;

use super::write_atomic;

#[test]
fn replacing_an_export_file_keeps_its_permissions() {
    let directory = tempfile::tempdir().expect("a scratch folder");
    let target = directory.path().join("users-api.postman_collection.json");
    std::fs::write(&target, b"{}").expect("the old export writes");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644))
        .expect("the old export's mode is set");

    write_atomic(&target, b"{\"new\": true}").expect("the export replaces the file");

    let mode = std::fs::metadata(&target)
        .expect("the export exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
    assert_eq!(
        std::fs::read(&target).expect("the export reads"),
        b"{\"new\": true}"
    );
}
