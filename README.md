# Pustman

A native, GPU-accelerated API client, written in Rust on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui).
It follows the Postman workflow, keeps your workspace as plain files in Git, and needs no account.

> **Status:** v1 is in progress. ✅ means the feature is merged with automated tests; 🚧 means partly done.
> Licence: GPL-3.0-or-later.

![Request editor](site/screenshots/request-editor.png)

## Pustman vs Postman

| | Pustman | Postman |
| --- | --- | --- |
| App | Native Rust, GPU-rendered | Electron |
| Account | None | Account and sign-in for most features |
| Sharing | Folder of plain files in your own Git repo | Cloud workspaces |
| Secrets | OS keychain; redacted from history, Console and exports | Vault and cloud variables |
| Telemetry | None | Yes |
| Scripts (`pm.*`) | Kept on import, shown read-only, never run | Run |
| Runner, monitors, mocks, flows, AI | Not in v1 | Yes |

## Features

### Requests and responses
- ✅ HTTP with params, path variables, headers, and body (raw, form, multipart, file); cURL paste and copy.
- ✅ Response views: Pretty, Raw, Hex and Preview, plus Find, save, Headers, Cookies, and a Timeline with phases and the redirect chain.
- ✅ Very large responses spill to disk instead of filling memory.
- ✅ Per-request TLS-verification switch, flagged visibly when off; proxy; client certificates; custom CA bundle.

### Auth
- ✅ Basic, Bearer, API key, Digest, AWS SigV4, JWT Bearer, OAuth 1.0, and OAuth 2.0.
- ✅ OAuth 2.0 supports PKCE, stores tokens in the keychain, and refreshes them.

### Variables and environments
- ✅ `{{variable}}` highlighting, autocomplete and hover; the narrowest scope wins.
- ✅ Shared, local and secret values. Secrets live in the OS keychain.
- ✅ Sending with an unresolved secret is blocked; Pustman never sends an empty string in its place.

### Protocols
- ✅ GraphQL: schema introspection with a cache, completion and validation, a schema explorer, docs, a checkbox query builder, and subscriptions over `graphql-transport-ws`.
- ✅ WebSocket, with saved messages and connection settings.
- ✅ Socket.IO v2, v3 and v4: emit, acks and listeners.
- ✅ Server-sent events: raw stream view, and optional reconnect with `Last-Event-ID`.
- ✅ gRPC: server reflection or `.proto` import, all four call kinds, metadata, and a status panel.
- ✅ gRPC-Web: pick it as the transport in the gRPC editor (unary and server streaming).

### Workspace, collections and Git
- ✅ Collections tree. A workspace is a folder of deterministic JSON files with atomic writes.
- ✅ Pustman detects changes made outside the app and flags problem files.
- ✅ Git panel: review changes by request name with a field-level diff, then commit, pull, push, and create or switch branches.
- ✅ History, Console, command palette, quick open (`Ctrl/Cmd-P`), and full keymaps.
- ✅ Tabs and drafts are restored after a restart for every protocol.
- ✅ Light and dark themes.

### Import and export
- ✅ Postman Collection v2.1 and v2.0, environments and globals. Unsupported fields are preserved, not dropped.
- ✅ OpenAPI 3.0 and 3.1, and Swagger 2.0. The import report lists anything that was skipped.
- ✅ cURL import and export.
- ✅ HAR 1.2 export from the Console, with secrets redacted.

## Build

```bash
cargo run -p pustman
```

Linux needs the development packages for `xkbcommon`, `wayland`, `x11-xcb`, `vulkan`, `fontconfig` and `freetype2`.
For contributor details, see [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
