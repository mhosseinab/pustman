//! A base64 HMAC secret is read in the standard and the URL-safe alphabet, padded or
//! not, as Postman reads it.

use super::decode_base64_secret;

#[test]
fn test_a_url_safe_base64_secret_decodes_like_the_standard_one() {
    let bytes: Vec<u8> = vec![0xfb, 0xff, 0xfe, 0x10];
    assert_eq!(
        decode_base64_secret("+//+EA==").as_deref(),
        Some(&bytes[..])
    );
    assert_eq!(
        decode_base64_secret("-__-EA==").as_deref(),
        Some(&bytes[..])
    );
    assert_eq!(decode_base64_secret("-__-EA").as_deref(), Some(&bytes[..]));
    assert_eq!(decode_base64_secret("not base64 !!"), None);
}
