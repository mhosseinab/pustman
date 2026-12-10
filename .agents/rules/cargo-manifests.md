---
paths:
  - "**/Cargo.toml"
---

# Cargo manifest traps

See the `pustman-feature-crate` skill for the template.

- Add every dependency to root `[workspace.dependencies]` first, then `dep.workspace = true` in the crate — versions are set in one place.
- `gpui`, `gpui_platform`, `gpui_util` must share one crates.io version. Mixed versions compile two gpuis and fail with confusing type mismatches.
- Zed's crates may be used or adapted under AGENTS.md › Licensing, but Zed's own crates depend on gpui by git rev, not on our crates.io gpui. Depending on one directly compiles a second gpui; copy or adapt its source into our crates instead (as `gpui_tokio` is).
- `test-support` features must forward to dependencies' `test-support` features, or fakes vanish in downstream tests.
- A domain crate (`api_model`, `variables`, `http_engine`, `storage`) gaining a UI-crate dependency is an architecture violation, not a shortcut.
