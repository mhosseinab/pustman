//! The default HAR file name never points at a file already there, so a second export
//! does not silently overwrite the first.

use super::first_free_path;

#[test]
fn test_the_default_export_path_skips_names_already_taken() {
    let directory = tempfile::tempdir().expect("the temp dir must be created");
    assert_eq!(
        first_free_path(directory.path()),
        directory.path().join("pustman-console.har")
    );

    std::fs::write(directory.path().join("pustman-console.har"), "{}")
        .expect("the first export must be written");
    assert_eq!(
        first_free_path(directory.path()),
        directory.path().join("pustman-console (2).har")
    );

    std::fs::write(directory.path().join("pustman-console (2).har"), "{}")
        .expect("the second export must be written");
    assert_eq!(
        first_free_path(directory.path()),
        directory.path().join("pustman-console (3).har")
    );
}
