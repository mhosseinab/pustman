# ADR-0010: Third-party dependencies for OpenAPI, GraphQL, OAuth 1.0 and gRPC-Web, the own OpenAPI parser, no Socket.IO crate, NTLM deferred

- **Status:** accepted
- **Date:** 2026-12-04
- **Source:** PRD §5 and the P1 feature list (decisions 2026-12-04)

## Context
OpenAPI import, GraphQL completion, OAuth 1.0, gRPC-Web and Socket.IO v2/v3 need new dependencies, added
together to the root `Cargo.toml` and `Cargo.lock`. Every crate
has to build on Rust 1.98.1, reuse our single rustls TLS stack and carry a licence compatible with
GPL-3.0-or-later.

## Decision
Four crates go into `[workspace.dependencies]`:

| Crate | Version | Licence (`cargo metadata`) | New transitive crates | Used by |
| --- | --- | --- | --- | --- |
| `serde_yaml_ng` | 0.10.0 | MIT | `unsafe-libyaml` 0.2.11 (MIT) | `api_model` (OpenAPI/Swagger YAML → `serde_json::Value`) |
| `graphql-parser` | 0.4.1 | MIT/Apache-2.0 | `combine` 4.6.9 (MIT); `thiserror` 1.0.69 (MIT OR Apache-2.0) was already in the graph | `http_engine` (GraphQL completion) |
| `sha1` | 0.10.7 (`"0.10.6"` req) | MIT OR Apache-2.0 | none new (digest 0.10 shared with `sha2`/`hmac`) | `http_engine` (OAuth 1.0 HMAC-SHA1) |
| `tonic-web` | 0.14.9, default features off | MIT (crates.io) | — | `grpc_client` (gRPC-Web) |

`cargo tree --workspace -i openssl-sys` still finds no package: no second TLS stack.
All licences are permissive and GPL-3.0-or-later compatible.

**(a) OpenAPI: our own lenient parser — an approved exception to AGENTS.md "never re-implement"**
(decided 2026-12-04). The strict model crates
(`openapiv3` 2.2 is 3.0-only, `oas3` 0.22 is 3.1-only) would be two crates plus a third Swagger 2.0 path,
and strict deserialisation rejects the sloppy real-world specs users import. The importer parses JSON or
YAML (`serde_yaml_ng`) into `serde_json::Value` and walks it leniently, reporting what it skipped.

**(b) No Socket.IO client crate.** `rust_socketio` 0.6 (and its fork `tf-rust-socketio` 0.9) speaks only
Engine.IO 4, so it does not solve Socket.IO v2/v3 at all. It also hard-depends on `native-tls` (OpenSSL on
Linux), a second `reqwest` (0.12) and a second `tokio-tungstenite` (0.21), and would bypass our proxy,
certificate settings and Console/redaction path. We extend our own `socketio.rs` with EIO 3.

**(c) NTLM deferred past v1.** NTLM authenticates a TCP connection, not a request; the three-leg
handshake needs a custom connector that pins one keep-alive connection, plus MD4/HMAC-MD5 and an
unaudited crate (`ntlmclient` 0.2). NTLM keeps round-tripping as `Unsupported` with a visible notice.

## Consequences
- Feature crates add `<crate>.workspace = true` to their own manifest; versions stay in the root.
- `sha1` 0.11 is already in the graph via another dependency; ours must stay on 0.10 while `hmac` is 0.12.
- The OpenAPI walk is ours to maintain; a later move to a model crate needs a new ADR.

## Dissent / alternatives rejected
- `serde_yaml` — archived and unmaintained. `serde_norway` would also do; one YAML crate is enough.
- `apollo-parser`/`apollo-compiler` — error-tolerant, but the current lines are pre-release; revisit if
  `graphql-parser`'s strict parse makes completion poor.
- `sha1` 0.11 — on digest 0.11, incompatible with our `hmac` 0.12 / `sha2` 0.10.
- Hand-rolled gRPC-Web framing — a re-implementation of `tonic-web`.
