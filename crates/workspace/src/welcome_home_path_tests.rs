//! The Recent list shows folders under the home folder as `~/…` (boards 9:337, 9:646).

use std::path::Path;

use crate::welcome::home_relative;

#[test]
fn test_a_folder_under_home_is_shown_with_a_tilde() {
    assert_eq!(
        home_relative(
            Path::new("/home/ada/work/payments"),
            Some(Path::new("/home/ada"))
        ),
        "~/work/payments"
    );
}

#[test]
fn test_a_folder_outside_home_keeps_its_full_path() {
    assert_eq!(
        home_relative(Path::new("/srv/api"), Some(Path::new("/home/ada"))),
        "/srv/api"
    );
    assert_eq!(home_relative(Path::new("/srv/api"), None), "/srv/api");
}
