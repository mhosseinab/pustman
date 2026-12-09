//! A branch name that is not UTF-8 still yields a status.

use super::parse_porcelain_bytes;

#[test]
fn a_branch_name_that_is_not_utf8_still_shows_in_the_status() {
    let stdout = b"# branch.oid 0000000000000000000000000000000000000000\n# branch.head feature/caf\xe9\n1 .M N... 100644 100644 100644 0 0 a.json\n";
    let status = match parse_porcelain_bytes(stdout) {
        Ok(status) => status,
        Err(error) => panic!("a non-UTF-8 branch name keeps the status readable: {error}"),
    };
    assert_eq!(status.branch, "feature/caf\u{fffd}");
    assert_eq!(status.dirty, 1);
}
