# Pustman — Contributor Guide

Pustman is a native, GPU-accelerated API client (a Rust port of the Postman workflow) built on
[GPUI](https://github.com/zed-industries/gpui), the UI framework behind the Zed editor.
Zed is our reference implementation for "how a large Rust desktop app should be built". When unsure how
to structure something, find the equivalent in Zed and follow its shape — and reuse its code where it fits
(see [Licensing](#licensing)).

## Where things live

| Need                                   | Go to                                                    |
| -------------------------------------- | -------------------------------------------------------- |
| Building any UI (views, components, styling, layout, Postman screens) | `.agents/skills/rust-gpui-ui-ux/`      |
| UI design reference (screen specs, states, tokens, fixtures) | `docs/design/` — how to use it and what wins in a conflict: `rust-gpui-ui-ux` skill, "Design source" |
| Writing GPUI tests                     | `.agents/skills/gpui-testing/`                           |
| Adding a crate / feature end to end    | `.agents/skills/pustman-feature-crate/`                  |
| Actions, keybindings, focus            | `.agents/skills/gpui-actions-keymaps/`                   |
| Settings + persistence                 | `.agents/skills/pustman-settings-persistence/`           |
| HTTP engine, variables, async          | `.agents/skills/pustman-http-engine/`                    |
| Implementing UI from a Figma design    | `.agents/skills/figma-to-gpui/`                          |
| Syncing Figma variables into the theme | `.agents/skills/figma-tokens-to-theme/`                  |
| Path-scoped rules                      | `.agents/rules/`                                         |

`.agents/` holds the skills and path-scoped rules. Skills follow the open `SKILL.md` format (`name` +
`description` frontmatter). **Before editing a file, read every rule in `.agents/rules/` whose `paths:`
globs match it.**

- For any UI work, load the `rust-gpui-ui-ux` skill before writing code, and follow its "Design source"
  section for the design reference (`docs/design/`).
- Before claiming a UI change works, run the relevant GPUI test and say which checklist items
  (`.agents/skills/rust-gpui-ui-ux/references/ux-checklist.md`) you verified and which you could not.

## Toolchain & dependencies

- Rust **1.100.0**, `edition = "2024"`, rustfmt `style_edition = "2024"` (toolchain pinned in `rust-toolchain.toml`; `style_edition` in `rustfmt.toml`).
- GPUI comes from **crates.io**, published from its own repository
  (<https://github.com/zed-industries/gpui>, Apache-2.0). All patterns and snippets in this repo were
  verified against `gpui` **0.3.0** (tag `v0.3.0`, commit `531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`).
  `gpui`, `gpui_platform` and `gpui_util` are released together, so bump them together:

  ```toml
  [workspace.dependencies]
  gpui          = "0.3.0"
  gpui_platform = { version = "0.3.0", features = ["font-kit", "wayland", "x11"] }
  gpui_util     = "0.3.0"
  gpui_tokio    = { path = "crates/gpui_tokio" }   # vendored from Zed; GPUI's repo does not ship it
  ```

  Bump the version deliberately, in its own commit, and re-check the skills' API notes when you do.
  GPUI tracks the latest stable Rust, so a bump may need a toolchain bump too. The root `Cargo.toml`
  carries the `[patch.crates-io]` fixes from GPUI's README that apply to our platforms.
- Linux build needs system packages for `xkbcommon`, `xkbcommon-x11`, `wayland-client`, `x11-xcb`,
  `vulkan`, `fontconfig`, `freetype2` (see GPUI's `docs/src/platforms/linux.md` for the canonical list).
- Reference source: `git clone --depth 1 --branch v0.3.0 https://github.com/zed-industries/gpui`.

## Commands

```sh
cargo check --workspace
cargo test --workspace                       # GPUI tests are deterministic; see gpui-testing skill
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo run -p pustman
scripts/check.sh                             # fmt, clippy, tests, no inline test modules; ends "CHECK OK"
```

Cargo uses at most 3 cores: the checked-in `.cargo/config.toml` sets `[build] jobs = 3` and
`RUST_TEST_THREADS=3` for every checkout. Don't raise it with `-j`, `--jobs` or `--test-threads`.

Run the narrowest command that proves your change (`cargo test -p request_editor some_test`) before the
workspace-wide ones.

## Architecture

One crate per feature, Zed style. Domain crates have no GPUI views; UI crates depend on domain crates,
never the reverse.

```
crates/
  pustman/              # binary: main.rs, init order, window setup, app menus
  ui/                   # OUR design system: tokens, components, prelude (our own components; Zed code may be adapted, see Licensing)
  theme/                # Theme, ThemeColors, StatusColors, light/dark JSON themes, ActiveTheme trait
  settings/             # SettingsStore, typed settings, assets/settings/default.json
  workspace/            # Workspace, Pane, Item, Dock, Panel, ModalLayer, toasts, status bar
  text_input/           # single + multi-line text editing (EntityInputHandler), syntax-free
  api_model/            # Request, Collection, Folder, Environment, Variable, Auth; Postman v2.1 import/export
  variables/            # {{var}} resolution, scopes, narrowest wins (precedence in the pustman-http-engine skill)
  http_engine/          # send/cancel requests (reqwest on gpui_tokio), timing, cookies, redirects
  storage/              # SQLite persistence (history, open tabs, UI state), key-value store
  collections_panel/    # left dock: tree of collections/folders/requests
  request_editor/       # Item: URL bar, method, params/headers/body/auth tabs
  response_viewer/      # status/time/size, body (pretty/raw/preview), headers, cookies
  environment_picker/   # PickerDelegate for active environment
  command_palette/      # action search
  history_panel/        # past requests
  workspace_store/      # on-disk workspace format (PRD §6.1): deterministic JSON, atomic writes, watcher
  secrets/              # OS keychain SecretStore (KeyringStore; MemorySecretStore in tests)
  console/              # console entries, ring buffer, HAR export, redaction
  git/                  # thin git CLI wrapper (smol::process): status, diff, commit, pull, push, branch
  gpui_tokio/           # Tokio runtime bridge for GPUI tasks, vendored from Zed (Apache-2.0)
  pustman_actions/      # every action + default keymaps; feature crates implement handlers
  websocket_client/     # WebSocket sessions (no GPUI views)
  grpc_client/          # gRPC calls and reflection (no GPUI views)
  updates/              # app version and the GitHub release check
  design_fixture/       # dev only: seeds the demo workspace the design harness captures
  integration_tests/    # end-to-end tests (secret redaction, workspace sharing)
assets/
  keymaps/default-{macos,linux,windows}.json
  settings/default.json
  themes/*.json
  icons/*.svg           # 16x16 Lucide-derived
```

Every **UI** crate exposes `pub fn init(cx: &mut App)` (domain crates expose plain functions and types); `main.rs` calls them in dependency order:
`settings → theme → ui → workspace → feature crates`.

Protocol crates (`websocket_client`, `grpc_client`, and a future `mqtt_client`) have no GPUI views and
share the `SessionEvent` shape from `docs/PRD.md` §9.

## Rules (traps, not maps)

These are the mistakes that actually bite in GPUI codebases. Zed enforces most with custom lints.

### Correctness
- Prioritise correctness and clarity over speed of delivery or cleverness.
- No `unwrap()`/`expect()` in non-test code, no panicking indexing (`vec[i]`) on data you don't control —
  use `.get(i)`, `?`, or a match.
- Never `let _ = fallible();`. Propagate with `?`, log with `.log_err()`, or handle explicitly.
- **Errors must reach the user.** A failed send, import, or save shows a toast/notification or inline
  error; it is never only logged. Async UI work ends in `detach_and_log_err(cx)` at minimum, preferably a
  user-visible notification.

### GPUI
- Never call `cx.notify()` or `Entity::update` inside `render`. Render is a pure function of state.
- Call `cx.notify()` after mutating state that affects rendering.
- Inside `entity.update(cx, |this, cx| …)` use the **inner** `cx`; never re-enter `update` on the same
  entity (it panics).
- **Dropping a `Task` cancels it.** Await it, `.detach()`/`.detach_and_log_err(cx)`, or store it in a
  field (e.g. `pending_send: Option<Task<()>>` — replacing it cancels the old request, which is what we want).
- Store `Subscription`s (`_subscriptions: Vec<Subscription>`); a dropped subscription stops firing.
- No blocking IO on the foreground thread: file, DB and network work go through `cx.background_spawn`
  or `gpui_tokio::Tokio::spawn`.
- String literals into `SharedString` via `SharedString::from_static("…")`; owned strings via `.into()`.
- Global element IDs must be unique per frame — derive IDs from stable model IDs, not indices that shift.
- Every interactive element is keyboard-reachable and has an accessible label.

### Async & concurrency
- Clone into async blocks with a shadowing block:
  `cx.spawn({ let client = self.client.clone(); async move |this, cx| { … } })`.
- In tests use GPUI timers (`cx.background_executor().timer(d)`), never `smol::Timer` or `std::thread::sleep`.
- Spawn processes with `smol::process`, never `std::process::Command::{spawn,output,status}`.
- Parse JSON with `serde_json::from_slice`, not `from_reader`.

### Reuse — SOLID, KISS, DRY
- **Never re-implement what already exists.** Before writing a helper, search the workspace crates and
  root `[workspace.dependencies]`; if either provides it, use it. Hand-rolling a codec, parser, encoder
  or utility we already depend on (e.g. base64 instead of the `base64` crate) is a review finding, not a
  scope workaround.
- Adding `dep.workspace = true` for an existing workspace dependency to the crate you are editing is
  always fine.
- DRY applies to meaning: one concept, one implementation; call it, don't copy it. KISS: the simplest
  code that meets the requirement, no speculative abstraction. SOLID as design pressure: small,
  single-purpose types and functions; depend on stable boundaries.

### Style
- Comments explain non-obvious *why*; never narrate *what*.
- Full-word names (`request`, not `req`; `response`, not `resp`).
- No `mod.rs`. Library roots are `src/<crate_name>.rs` set via `[lib] path`.
- Prefer editing existing files to adding new ones; prefer adding to an existing crate over a new one
  unless the feature is independently testable.
- `[lints] workspace = true` in every crate.

## Tests

- Unit tests live next to their code as `src/<file>_tests.rs`, wired with
  `#[cfg(test)] #[path = "<file>_tests.rs"] mod tests;`. **No inline `mod tests {` in `src/*.rs`** —
  `scripts/check.sh` fails on it.
- Integration tests live in `crates/<crate>/tests/`; shared helpers in `src/test_support.rs`.
- Don't weaken an existing test to make a change pass. If a test's expectation is genuinely wrong,
  fix it in its own clearly described change.
- Test names are behavior sentences (`test_unresolved_secret_never_sends_an_empty_string`).

## Docs

Docs ship with the code they describe: a doc edit lands in the same commit as the change it describes
(e.g. `docs/ARCHITECTURE.md` gains the crate it maps).

## Security (it's an API client — it handles secrets)
- Never log request/response bodies, `Authorization` headers, cookies, or variable values marked secret.
  Dependencies trace exactly those (aws-sigv4 traces the request URL and header values), so any logger
  or tracing subscriber must cap the `aws_sigv4`, `hyper` and `reqwest` targets at `warn` and never
  honour `LOG_SIGNABLE_BODY`; whoever adds one tests that cap.
- Secret variables are stored via the OS keychain, not in plain SQLite/JSON.
- TLS verification is on by default; disabling it is a per-request, visibly-flagged setting.
- Imported collections are untrusted data: no script execution without explicit user opt-in.

## Licensing

Pustman is licensed **GPL-3.0-or-later** (`LICENSE`, adopted by the owner on 2026-12-04). GPUI
(`gpui`, `gpui_platform`, `gpui_util`) is Apache-2.0 and comes from its own repository via crates.io.
Zed's crates may also be used directly: the Apache-2.0 ones (`gpui_tokio`, vendored as `crates/gpui_tokio`,
`http_client`, `reqwest_client`, `collections`, `util`, `refineable`) and the GPL-3.0 ones (`ui`, `theme`,
`workspace`, `settings`, `git_ui`, `picker`, `editor`, …) alike. When copying or adapting Zed source, keep its
copyright notice, add a header comment naming the Zed file and pinned revision it came from, and keep
the code on our own crates and theme tokens rather than pulling in Zed's whole app stack. Never copy
from a project whose licence is incompatible with GPL-3.0.

## Rule hygiene

Add a rule here or in `.agents/rules/` only if it is non-obvious, has bitten us more than once, and is
actionable. Rules describe traps to avoid, not maps of the code. State each fact in exactly one place and
link to it from elsewhere.
