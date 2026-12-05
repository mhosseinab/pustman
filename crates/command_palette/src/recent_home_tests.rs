//! Board 24:2869: recent rows show folders under the home folder as `~/…`.

use std::path::Path;

use super::home_relative;

#[test]
fn test_a_folder_outside_home_keeps_its_full_path() {
    assert_eq!(home_relative(Path::new("/srv/api")), "/srv/api");
}

#[test]
fn test_a_folder_under_home_is_shown_with_a_tilde() {
    let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) else {
        return;
    };
    let folder = Path::new(&home).join("work/commerce-api");
    assert_eq!(home_relative(&folder), "~/work/commerce-api");
}
