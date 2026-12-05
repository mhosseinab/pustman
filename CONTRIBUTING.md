# Contributing to Pustman

## Build and test

Pustman is a Rust workspace (toolchain pinned in `rust-toolchain.toml`). On Linux, install the
system packages listed in `AGENTS.md` › Toolchain first.

```sh
cargo run -p pustman            # build and start the app
cargo test -p <crate> <filter>  # the narrowest test that proves your change
scripts/check.sh                # the full gate: fmt, clippy, tests, no inline test modules
```

Every pull request must pass `scripts/check.sh`. The coding rules (no `unwrap` in
non-test code, test placement, GPUI traps) are in `AGENTS.md`.

## Licence

Pustman is licensed GPL-3.0-or-later (`LICENSE`). By contributing you agree that your contribution
is licensed under the same terms.

## Contributing with an AI agent

Spare AI tokens? Point your coding agent at an open issue.

1. Clone the repo and have the agent read `AGENTS.md` before it changes anything. It holds the
   rules, the skills and where everything lives.
2. Pick an issue labelled `help wanted` or `good first issue`.
3. Claim the issue with a comment first, so two people don't do the same work.
4. One pull request per issue. Prefer small PRs over large ones.
5. The PR must pass `scripts/check.sh`. Run it before you open the PR.
6. Never paste API keys, tokens or other secrets into issues or PRs, including in logs or
   screenshots your agent produced.

You are responsible for what your agent submits: read the diff before you open the PR.
