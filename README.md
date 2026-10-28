# Funnel

Desktop API client for **gRPC, REST and WebSocket**, built with Rust and egui. It runs natively on macOS (Apple Silicon and Intel) and Windows 10/11, with no webview.

The design comes from [`design_handoff_funnel/`](design_handoff_funnel/README.md). This repository contains the **MVP** from the release plan.

## Features (MVP)

| Area | Status | Screens |
|---|---|---|
| REST: Params ↔ URL sync, Headers (auto from Body/Auth), Body None/JSON/Form/Multipart/Raw, Auth Bearer/Basic/API key, Options | ✅ | 04–06 |
| gRPC unary, dynamic from `.proto` files (no `protoc` needed) **or straight from a running server (server reflection)**, TLS on/off, metadata, Fill example. Switching method rebuilds the message from that method's input type. Messages are checked only against the proto itself; Funnel adds no rules of its own | ✅ | 03 |
| WebSocket: connect, log + filters, JSON inspector (changed values highlighted), composer, saved messages | ✅ | 07–08 |
| Import from one place: `.proto`, gRPC server (reflection), Postman collection/env, `.env`, cURL (paste or file), with preview. Importing the same service again updates it instead of duplicating it | ✅ | 01–02 |
| Collections tree, preview tabs, ● unsaved, `+ New` menu, **right-click / `⋯` menu** (new request or folder right there, duplicate ⌘D, rename F2, delete), delete with confirm + **Undo** 10 s | ✅ | 09, 31–32 |
| Environments matrix, missing values, Production protection, secrets in the **OS keychain** | ✅ | 12 |
| History with automatic diff against a successful attempt, Resend | ✅ | 10–11 |
| States: sending (per phase + Cancel), unreachable, timeout + retry, TLS, large response, empty | ✅ | 38–43 |
| Menu bar, ⌘K command palette, shortcuts, Settings | ✅ | 34–37 |
| **Tests** (functional): a suite runs requests from Collections in order, N iterations. Checks on status, response time, a body field (`data.items[0].id`) or a header. Values saved from a response (`{{token}}`) flow to later steps. A failed step skips the rest of that iteration. Live progress + Stop, then a report with summary, avg/p95, filter and the failed checks with what came back. Suites are YAML in `workspace/tests/`; reports in `test_runs.jsonl`. Test runs stay out of History | ✅ | 17 |
| Scenarios (flow map), Load test, Git UI, Jev AI | v1.1 / v2 (from the release plan) | 13–16, 18–30 |

## Architecture (clean architecture)

```
crates/
├── funnel-domain          Entities + pure rules. No IO, no async, no UI.
│                          Request, Collection, Environment, History, {{variable}}, URL↔params, header diff
├── funnel-application     Use cases + ports (traits). Depends only on the domain.
│                          RequestService, ImportService (cURL/Postman/.proto), EnvironmentService, HistoryService
├── funnel-infrastructure  Adapters that implement the ports.
│                          reqwest (HTTP), tonic + prost-reflect + protox (gRPC), tokio-tungstenite (WS),
│                          YAML/JSON files, keyring (OS keychain)
└── funnel-desktop         Presentation (egui) + composition root (main.rs).
                           state/ · ui/{theme,kit,shell,views,dialogs} · controller/ · actions.rs
```

Dependency rule: `desktop → infrastructure → application → domain`, and **the domain knows nothing about the other layers**. Inside the desktop crate:

- **Views** (`ui/views`) only draw the UI and send an `Action`. They never call services or do IO.
- The **controller** (`controller/`) is the only place that runs use cases and async work (tokio). Results come back through a channel and then trigger `ctx.request_repaint()`.
- **`ui::kit`** holds the reusable widgets from handoff §04: primary/secondary buttons, status banner, segmented control, toggle, key–value table, code editor, empty state. Every colour and font comes from `ui/theme.rs`, matching the design tokens.

## Running

Requires Rust stable (1.80+).

```bash
cargo run -p funnel-desktop            # debug
cargo run -p funnel-desktop --release  # fast
cargo test --workspace                 # 21 unit + integration tests
cargo test -p funnel-infrastructure -- --ignored   # live HTTP/gRPC/WS + reflection tests (needs internet)
FUNNEL_REFLECT=localhost:8081 cargo test -p funnel-infrastructure reflection -- --ignored --nocapture  # your own server
```

On first run, click **Try a sample collection** to get REST (httpbin.org), gRPC (grpcb.in, TLS) and WebSocket (postman-echo) requests that can be sent straight away.

### Where data is stored

| Data | Location |
|---|---|
| Collections and test suites (YAML, safe to put in Git) | `<data>/workspace/collections/*.yaml`, `<data>/workspace/tests/*.yaml` |
| Environments (no secrets) · History · Test reports · Settings | `<data>/environments.json` · `history.jsonl` · `test_runs.jsonl` · `settings.json` |
| Secret values | macOS Keychain / Windows Credential Manager |

`<data>` is `~/Library/Application Support/app.Funnel.Funnel` on macOS and `%APPDATA%\Funnel\Funnel\data` on Windows.

Environment variables for development:

- `FUNNEL_HOME=/some/folder` puts all data in one folder (portable).
- `FUNNEL_WORKSPACE=/repo/api` moves only the collections, for example into a Git repo.
- `FUNNEL_SECRETS=memory` keeps secrets in memory only (testing, does not touch the keychain).

## Building for macOS and Windows

**macOS** (universal: Apple Silicon + Intel):

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release -p funnel-desktop --target aarch64-apple-darwin
cargo build --release -p funnel-desktop --target x86_64-apple-darwin
mkdir -p dist/Funnel.app/Contents/MacOS
lipo -create -output dist/Funnel.app/Contents/MacOS/funnel \
  target/aarch64-apple-darwin/release/funnel target/x86_64-apple-darwin/release/funnel
cp packaging/macos/Info.plist dist/Funnel.app/Contents/
```

**Windows** (run on Windows, with the MSVC Build Tools installed):

```powershell
cargo build --release -p funnel-desktop   # → target\release\funnel.exe (no console window)
```

The workflow [`.github/workflows/build.yml`](.github/workflows/build.yml) does all of this automatically on every push: fmt + clippy + tests on macOS and Windows, then uploads `Funnel-macos-universal.zip` and `funnel.exe` as artifacts.

## Checking the UI against the mockups

```bash
cargo build -p funnel-desktop --features screenshot
FUNNEL_HOME=/tmp/f FUNNEL_SECRETS=memory FUNNEL_SCREENSHOT=out.png \
FUNNEL_SCRIPT=sample,send ./target/debug/funnel
```

The script renders the window to a PNG and then closes. Steps: `sample`, `send`, `history`, `env`, `settings`, `tests`, `import`, `server:HOST:PORT`, `apply`, `delete`, `confirm`, `tab:N`, `palette`, `hover:X:Y`, `rclick:X:Y`, `addtest:N`, `failcheck`, `runtest`.

## Known MVP limits

- gRPC: unary only. Streaming methods are imported but cannot be sent yet. Validation rules declared in the proto (`buf.validate` / `protoc-gen-validate`) are not enforced client-side; the server still applies them.
- On macOS the menu lives inside the window (not the system menu bar) and the app is not code-signed. Gatekeeper will ask for confirmation on first launch.
- Request timing shows "connect + first byte" and "download". reqwest does not expose separate DNS/TLS times.

Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License, see `crates/funnel-desktop/assets/fonts`).
