//! S3 Object Lambda and S3 Express sign the path as S3 does, so keys with `//`, `%` or
//! `+` sign correctly there too.

use super::is_s3;

#[test]
fn test_s3_object_lambda_and_s3_express_use_the_s3_path_rules() {
    for service in ["s3", "S3", "s3-object-lambda", "s3express"] {
        assert!(is_s3(service), "{service}");
    }
    for service in ["execute-api", "s3-control", ""] {
        assert!(!is_s3(service), "{service}");
    }
}
