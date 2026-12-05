# AWS Signature v4 test-suite cases

Three cases of the AWS SigV4 signing test suite, used by `src/sigv4_tests.rs`. Only the
cases and files those tests read are copied; the bytes are unchanged.

| Case | Used by |
| --- | --- |
| `get-vanilla/` | `get_vanilla_matches_aws_suite` |
| `post-x-www-form-urlencoded/` | `post_with_body_matches_aws_suite` |
| `get-vanilla-with-session-token/` | `session_token_adds_security_token_header` |

Each case keeps the suite's `context.json` (credentials, region, service, timestamp, whether the
body hash is sent as `x-amz-content-sha256`), `request.txt` (the request to sign),
`header-canonical-request.txt` and `header-signed-request.txt` (the expected results).

## Provenance

- Copied from the `aws-sigv4` 1.6.6 crate as published on crates.io (the version pinned in the
  workspace `Cargo.lock`, checksum
  `6c5aa04c533733a77879294f1854c27b3715cc50ea71756d1f6a958702b1a9fb`), directory
  `aws-signing-test-suite/v4/<case>/`. Upstream source:
  <https://github.com/smithy-lang/smithy-rs/tree/main/aws/rust-runtime/aws-sigv4/aws-signing-test-suite>.
- That suite is in turn "taken from the CRT test suite"
  <https://github.com/awslabs/aws-c-auth/tree/v0.9.0/tests/aws-signing-test-suite> (the crate's own
  README).
- Licence: Apache License 2.0, copied alongside as `LICENSE`. Copyright Amazon.com, Inc. or its
  affiliates.

The credentials (`AKIDEXAMPLE` / `wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY` and the example session
token) are AWS's published documentation examples. They are not real keys.
