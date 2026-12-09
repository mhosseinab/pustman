//! The total size cap on a spilled body, and what happens after a failed push.

use super::SpillWriter;

#[tokio::test]
async fn test_body_past_the_size_cap_is_refused_with_a_too_large_error() {
    let mut writer = SpillWriter::new(4).with_max_total(10);
    writer.push(b"12345678").await.expect("under the cap");
    let error = writer
        .push(b"abc")
        .await
        .expect_err("a chunk past the cap is refused");
    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
    assert!(error.to_string().contains("too large"), "{error}");
}

#[tokio::test]
async fn test_writer_refuses_every_push_and_the_body_after_a_failed_push() {
    let mut writer = SpillWriter::new(4).with_max_total(6);
    writer.push(b"1234").await.expect("under the cap");
    assert!(writer.push(b"5678").await.is_err());
    assert!(
        writer.push(b"5").await.is_err(),
        "a later chunk that would fit is still refused: the body has a hole"
    );
    assert!(writer.into_body().await.is_err());
}

#[tokio::test]
async fn test_body_exactly_at_the_cap_is_stored_whole() {
    let mut writer = SpillWriter::new(4).with_max_total(8);
    writer.push(b"12345678").await.expect("at the cap");
    let body = writer.into_body().await.expect("the body");
    let crate::ResponseBody::Spilled { total_len, .. } = body else {
        panic!("a body over the memory limit spills");
    };
    assert_eq!(total_len, 8);
}
