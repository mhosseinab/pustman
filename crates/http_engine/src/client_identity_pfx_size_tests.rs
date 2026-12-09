//! A file far larger than any PFX is refused by name before it is read in full or
//! parsed (REQ-HTTP-10).

use super::{MAX_PFX_LEN, read_pfx};
use crate::TransportError;

#[test]
fn test_a_file_too_large_to_be_a_pfx_is_refused_by_name() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("huge.pfx");
    let len = usize::try_from(MAX_PFX_LEN + 1).expect("fits in memory");
    std::fs::write(&path, vec![0_u8; len]).expect("a test file");

    let error = read_pfx(&path, "passphrase-REDACTED-example").expect_err("too large");

    match error {
        TransportError::Io { detail } => {
            assert!(detail.contains("huge.pfx"), "{detail}");
            assert!(detail.contains("too large"), "{detail}");
        }
        other => panic!("expected an Io error, got {other:?}"),
    }
}
