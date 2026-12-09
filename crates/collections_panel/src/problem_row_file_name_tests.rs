//! A problem row names its file: every problem path shares its leading folders, so the
//! row shows the file name, which tells one problem row from another.

use crate::tree::problem_file_name;

#[test]
fn test_problem_rows_under_one_folder_name_their_own_files() {
    let names = [
        "collections/commerce-api/orders/refund-order.request.json",
        "collections/commerce-api/orders/cancel-order.request.json",
    ]
    .map(|path| problem_file_name(path).to_string());
    assert_eq!(
        names,
        [
            String::from("refund-order.request.json"),
            String::from("cancel-order.request.json"),
        ],
        "each row leads with what differs between them"
    );
}

#[test]
fn test_a_problem_path_with_no_file_name_is_shown_whole() {
    assert_eq!(problem_file_name("..").as_ref(), "..");
}
