<div align="center">

<img src="site/logo.svg" width="112" height="112" alt="Pustman logo: an orange geometric crab">

# Pustman

**A native, GPU-accelerated API client written in Rust.**<br>
The Postman workflow, without Electron, an account, or telemetry. <br>Your workspace is plain files in your own Git repo.

[![CI](https://github.com/mhosseinab/pustman/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/mhosseinab/pustman/actions/workflows/ci.yml)
[![Version](https://img.shields.io/github/v/tag/mhosseinab/pustman?sort=semver&label=version)](https://github.com/mhosseinab/pustman/tags)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
[![Rust 1.100](https://img.shields.io/badge/rust-1.100-orange?logo=rust)](rust-toolchain.toml)
[![Built on GPUI](https://img.shields.io/badge/UI-GPUI-8A2BE2)](https://github.com/zed-industries/zed/tree/main/crates/gpui)
[![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey)](#install)
[![Open issues](https://img.shields.io/github/issues/mhosseinab/pustman)](https://github.com/mhosseinab/pustman/issues)

[Website](https://mhosseinab.github.io/pustman/) ·
[Download](https://github.com/mhosseinab/pustman/releases) ·
[Features](#features) ·
[Build from source](#build-from-source) ·
[Contributing](CONTRIBUTING.md)

<a href="https://apps.microsoft.com/detail/9pns6sdkl7b3"><img src="https://get.microsoft.com/images/en-us%20dark.svg" width="200" alt="Download from the Microsoft Store"></a>

<br>

<img src="site/screenshots/request-editor.png" alt="Pustman's request editor with a response" width="900">

</div>

> [!NOTE]
> Pustman is in **beta**. ✅ means a feature is merged with automated tests; 🚧 means it is partly done.

## Why Pustman

| | Pustman | Postman |
| --- | --- | --- |
| ⚡ App | Native Rust, GPU-rendered | Electron |
| 👤 Account | None | Account and sign-in for most features |
| 🗂️ Sharing | Folder of plain files in your own Git repo | Cloud workspaces |
| 🔐 Secrets | OS keychain; redacted from history, Console and exports | Vault and cloud variables |
| 📡 Telemetry | None | Yes |
| 📜 Scripts (`pm.*`) | Kept on import, shown read-only, never run | Run |
| 🧪 Runner, monitors, mocks, flows, AI | Not in v1 | Yes |

## Features

<table>
<tr>
<td width="50%" valign="top">

### 🚀 Requests and responses
- ✅ HTTP with params, path variables, headers and body (raw, form, multipart, file)
- ✅ Paste a cURL command to import it; copy any request as cURL
- ✅ Pretty, Raw, Hex and Preview views, with Find and save
- ✅ Headers, Cookies, and a Timeline with phases and the redirect chain
- ✅ Very large responses spill to disk instead of filling memory
- ✅ Per-request TLS verification (flagged when off), proxy, client certificates, custom CA

</td>
<td width="50%" valign="top">

### 🔑 Auth
- ✅ Basic, Bearer, API key, Digest, AWS SigV4, JWT Bearer
- ✅ OAuth 1.0 and OAuth 2.0 with PKCE
- ✅ OAuth tokens kept in the keychain and refreshed

### 🧩 Variables and environments
- ✅ `{{variable}}` highlighting, completion and hover; the narrowest scope wins
- ✅ Shared, local and secret values; secrets live in the OS keychain
- ✅ An unresolved secret blocks the send; it is never sent as an empty string

</td>
</tr>
<tr>
<td valign="top">

### 🔌 Protocols
- ✅ **GraphQL**: introspection with a cache, a foldable schema explorer, docs, a checkbox query builder, validation, and subscriptions over `graphql-transport-ws`
- ✅ **WebSocket**, with saved messages and connection settings
- ✅ **Socket.IO** v2, v3 and v4: emit, acks and listeners
- ✅ **Server-sent events**, with optional reconnect using `Last-Event-ID`
- ✅ **gRPC**: server reflection or `.proto` import, all four call kinds, metadata, timeouts with cancel and retry
- ✅ **gRPC-Web** as a transport in the gRPC editor

</td>
<td valign="top">

### 🗃️ Workspace and Git
- ✅ A workspace is a folder of deterministic JSON files with atomic writes
- ✅ Changes made outside the app are picked up; problem files are flagged
- ✅ Git panel: review changes by request name with a field-level diff, then commit, pull, push and switch branches
- ✅ History, Console, command palette and quick open
- ✅ Tabs and drafts are restored after a restart
- ✅ Light and dark themes

### 📦 Import and export
- ✅ Postman Collection v2.1 and v2.0, environments and globals; unknown fields are preserved
- ✅ OpenAPI 3.0 and 3.1, Swagger 2.0, with a report of anything skipped
- ✅ cURL import and export; HAR 1.2 export with secrets redacted

</td>
</tr>
</table>

## Screenshots

<table>
<tr>
<td><img src="site/screenshots/graphql.png" alt="GraphQL editor with the schema explorer"><br><sub>GraphQL editor and schema explorer</sub></td>
<td><img src="site/screenshots/websocket.png" alt="WebSocket session"><br><sub>WebSocket session</sub></td>
</tr>
<tr>
<td><img src="site/screenshots/timeline.png" alt="Response timeline with phases"><br><sub>Timeline with phases and redirects</sub></td>
<td><img src="site/screenshots/git-panel.png" alt="Git panel with a field-level diff"><br><sub>Git panel with a field-level diff</sub></td>
</tr>
<tr>
<td><img src="site/screenshots/environments.png" alt="Environment editor"><br><sub>Environments and secrets</sub></td>
<td><img src="site/screenshots/request-editor-light.png" alt="Request editor in the light theme"><br><sub>Light theme</sub></td>
</tr>
</table>

## Install

Download a build for your platform from [Releases](https://github.com/mhosseinab/pustman/releases):

| Platform | Package |
| --- | --- |
| 🐧 Linux x86_64 | `.deb` for Debian/Ubuntu, or a `.tar.gz` with a desktop-entry installer |
| 🍎 macOS (Apple silicon) | `.dmg` |
| 🪟 Windows x86_64 | installer (`-setup.exe`) or `.zip` |

On Windows you can also install from the [Microsoft Store](https://apps.microsoft.com/detail/9pns6sdkl7b3), which keeps Pustman updated for you.

## Keyboard shortcuts

Linux and Windows shown; on macOS use <kbd>Cmd</kbd> in place of <kbd>Ctrl</kbd>.

| Action | Shortcut |
| --- | --- |
| Send request | <kbd>Ctrl</kbd> + <kbd>Enter</kbd> |
| Focus the URL bar | <kbd>Ctrl</kbd> + <kbd>L</kbd> |
| Quick open | <kbd>Ctrl</kbd> + <kbd>P</kbd> |
| Command palette | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>P</kbd> |
| New tab / close tab | <kbd>Ctrl</kbd> + <kbd>T</kbd> / <kbd>Ctrl</kbd> + <kbd>W</kbd> |
| Save | <kbd>Ctrl</kbd> + <kbd>S</kbd> |
| Find in response | <kbd>Ctrl</kbd> + <kbd>F</kbd> |
| Toggle sidebar | <kbd>Ctrl</kbd> + <kbd>\\</kbd> |
| Toggle Console | <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>C</kbd> |
| Git panel | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>G</kbd> |

## Workspace files

A workspace is a folder of JSON files you can keep in Git. Two things are worth knowing when
other tools share that folder or something goes wrong mid-save:

- Pustman reads every file under `collections/` named `collection.json` or `folder.json`, or
  ending in `.request.json`, `.graphql.json`, `.websocket.json`, `.socketio.json` or
  `.grpc.json`, and every file under `environments/` ending in `.environment.json`, as one of
  its items. Another tool's file with such a name (a `schema.graphql.json` next to your
  requests, say) is shown in the Collections tree as a problem file. Keep such files outside
  those two folders.
- Changing a request's type changes its file suffix: Pustman writes the new file, then removes
  the old one. If it is stopped in between, two files carry the same request id. The tree
  flags the second one as a duplicate and changes neither; delete the one you do not want.

## Build from source

```bash
git clone https://github.com/mhosseinab/pustman
cd pustman
cargo run -p pustman
```

The Rust toolchain is pinned in `rust-toolchain.toml`. On Linux, install the development packages for
`xkbcommon`, `wayland`, `x11-xcb`, `vulkan`, `fontconfig`, `freetype2` and `dbus` first.

Run the same checks as CI with `scripts/check.sh`.

## Contributing

Issues and pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md); [AGENTS.md](AGENTS.md)
explains how the code is organised and the rules it follows.

## License

[GPL-3.0-or-later](LICENSE). Pustman is built on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
from the Zed editor. It is not affiliated with or endorsed by Postman, Inc.
