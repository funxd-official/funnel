# Funnel

Desktop API client for **gRPC, REST and WebSocket**, built with Rust and egui. It runs natively on macOS (Apple Silicon and Intel) and Windows 10/11, with no webview.

The design comes from [`design_handoff_funnel/`](design_handoff_funnel/README.md). This repository contains the **MVP** from the release plan.

## Features (MVP)

| Area | Status | Screens |
|---|---|---|
| REST: Params ↔ URL sync, Headers (auto from Body/Auth), Body None/JSON/Form/Multipart/Raw, Auth Bearer/Basic/API key (a `{{variable}}` shows in every field, also the password, and one with no value in the active environment is named), request/response divider you can drag (remembered; double-click resets), Options | ✅ | 04–06 |
| Headers and gRPC metadata as **JSON**: `Table | JSON` switch to paste or edit `{"authorization": "Bearer {{token}}"}` (an array sends a key once per item; invalid JSON says where and keeps the rows), or paste a JSON object straight into an empty Key cell | ✅ | 03–04 |
| gRPC unary, dynamic from `.proto` files (no `protoc` needed) **or straight from a running server (server reflection)**, TLS on/off, metadata, Fill example. Switching method rebuilds the message from that method's input type. Messages are checked only against the proto itself; Funnel adds no rules of its own. The method picker shows where its methods come from, with ↻ to read them again (from the server for a loaded schema, from disk for `.proto`); a folder's right-click menu and a schema error offer **Reload schema from server** too, so a changed server needs no new import | ✅ | 03 |
| WebSocket: connect, log + filters, JSON inspector (changed values highlighted), composer, saved messages | ✅ | 07–08 |
| Import from one place: `.proto`, gRPC server (reflection), JSON collections and environments, `.env`, cURL (paste or file, or paste a cURL command straight into the URL field, like Postman), with preview. Importing the same service again updates it instead of duplicating it | ✅ | 01–02 |
| `.proto` files that import others, like `protoc -I` / buf: imports next to the file or relative to a folder above it (`proto/orders/v1/x.proto` importing `common/v1/money.proto` finds `proto/`), Google's well-known types built in, option-only protos (`google/api/annotations.proto`, `validate/validate.proto`, `buf/validate`, openapiv2, gogoproto) left out when their files aren't there — they don't change the message. Anything else missing: the Import dialog names it and **Choose the folder that has …** remembers that folder on this computer (Settings › General › Proto imports). The import is bundled with all its imports into one `.binpb`, so teammates need none of the files | ✅ | 01–02 |
| Collections tree, preview tabs (can be turned off in Settings › Requests), ● unsaved, `+ New` menu, **drag & drop** (reorder, into folders, across collections; Esc cancels) and **Move to ▸**, **right-click / `⋯` menu** (new request or folder right there, duplicate ⌘D, rename F2, delete), delete with confirm + **Undo** 10 s; closed folders stay closed after a restart (per workspace) | ✅ | 09, 31–32 |
| Environments matrix, missing values, Production protection, secrets in the **OS keychain**; a **⋯** menu on every environment (Set active, Rename, Import .env…, **Export…**, Delete); **Export** to `.env` or JSON (the `name` + `values` layout other API tools import), secrets in or left empty, a live preview, and optionally **locked with a password** (Argon2id + XChaCha20-Poly1305, `ENC[v1:…]` values that only Funnel opens); importing a locked file asks for the password (a wrong one imports nothing) | ✅ | 12 |
| **Capture** (REST and gRPC): a request's **Capture** tab holds `variable ← body path` or `← header` rules; after every 2xx (gRPC OK) the values go to the active environment, e.g. a login's token into `{{token}}`. A failed response or a missing path keeps the old value and says so. Right-click a line of a JSON response: **Copy value**, **Capture to variable…** (once, or also as a rule) or **Capture on every send**. Only the rules are saved with the request (and shared through Git); values stay on the computer, secrets in the keychain. In Tests the same rules feed later steps | ✅ | — |
| **Request as cURL**: `</> cURL` above the URL (`</> grpcurl` for gRPC) shows the command with the active environment's values and the Auth tab, to copy; it says when a variable has no value or a secret is in it. Edit menu and Ctrl+K › **Copy as cURL** copy it straight away | ✅ | — |
| **Metadata presets** (gRPC): **Presets ▾** in the Metadata tab fills in a named set, e.g. one per role; a key the request already has is replaced, the rest stays. *Save as preset…* keeps the current metadata, *Manage presets…* edits them all. Kept on this computer (`settings.json`), not shared through Git; use `{{variables}}` for tokens | ✅ | — |
| **Variables where they are used**: a new `{{example}}` typed in a URL, server, params, headers, body or Auth is added to the environments when you leave the field. The pointer on any `{{variable}}` opens a card with its value in the active environment, and typing there changes it; a secret stays masked until you click into it | ✅ | — |
| **Generated values**, with Postman's names: `{{$guid}}` / `{{$randomUUID}}` (UUID v4), `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`, new each time one is used. **UUID ▾** above a JSON or Raw body and a gRPC message, or a right-click in a URL, header or body, inserts one, or a fixed UUID. In a load test the calls get up to 1,000 different values | ✅ | — |
| **Scripts** (REST and gRPC): **Pre-request** and **Post-response** code in **Go**, with a `pm` package like Postman's, see [Scripts](#scripts). They also run in functional tests; not in load tests | ✅ | — |
| **Show password**: the eye in Auth › Basic shows or hides the password, for that tab until it is closed | ✅ | — |
| **Response position**: the response next to the request or below it (the two buttons in the response header's corner, View › Response below, ⌘K, Settings › Appearance), each with its own divider that is kept | ✅ | — |
| **Save Response** (REST and gRPC): Save Response ▾ in the response header. *Save as example* keeps the request (`{{variables}}` unresolved) and the response as `collections/examples/<request id>.examples/<name>.yaml`, shown as an *e.g.* row under the request and opened in its own tab (edit the request, status, body, headers; Save Example / ⌘S; ● until saved; closing asks Save / Discard; the request itself never changes). Rename with F2 or a double-click, Delete with an 8 s Undo. *Save response to file* uses the content-type's extension (gRPC: the message as .json). Binary REST bodies can only be saved to a file | ✅ | 06.8–06.12 |
| **Indent guide in the tree**: the pointer on an open folder, or on anything in it, draws a thin line down that folder's contents (the innermost folder only) | ✅ | — |
| **Status banner folds away**: the response's status banner hides by itself 3 s after a success and 8 s after an error (not while the pointer is on it); a short label such as `● 500 · 5 ms` stays in the response header and shows it again on a click | ✅ | — |
| **Tabs**: a closed tab comes back with ⇧⌘T (Ctrl+Shift+T), File › Reopen closed tab or the toast's Reopen (the last 10 closes); the tabs open at quit, unsaved edits included, come back at launch (Settings › General › Reopen tabs from last time, on by default) | ✅ | — |
| **Sidebar width**: drag the sidebar's right edge (200–480 px), kept after a restart, double-click it for the default width; the Settings page keeps its own fixed width | ✅ | — |
| History with automatic diff against a successful attempt, Resend. It keeps the newest 500 entries and the first 128 KB of each body, hides `Authorization`, `Cookie` and their kin as well as environment secrets, and says so when it can't be saved | ✅ | 10–11 |
| States: sending (per phase + Cancel), unreachable, timeout + retry, TLS, large response, empty | ✅ | 38–43 |
| Menu bar, ⌘K command palette, ⌘P sidebar search, shortcuts, Settings | ✅ | 34–37 |
| **Tests** (functional): a suite runs requests from Collections in order, N iterations. Checks on status, response time, a body field (`data.items[0].id`) or a header. Values saved from a response (`{{token}}`) flow to later steps. A failed step skips the rest of that iteration. Live progress + Stop, then a report with summary, avg/p95, filter and the failed checks with what came back. Suites are YAML in `workspace/tests/`; reports in `test_runs.jsonl`. Test runs stay out of History | ✅ | 17 |
| **Git panel**: connect a folder (git init, or get the team's repository) with GitHub / GitLab / Bitbucket or any URL; **Open from Git** (clone a team's collection, Funnel repositories first; the Branch dropdown lists the repository's branches with the default one marked and chosen, also for private repositories with the signed-in account; if they can't be listed, type one) and fill in environment values after; **Changes** per request, test and environment list in plain words, readable diff or the raw file, Discard with a confirm (Undo); commit (⌘↵) and Commit & Push; Pull / Push with counts, auto-check every 5 min; push outcomes: pushed (toast with **Create pull/merge request ↗**), rejected (**Pull & push**), sign-in needed (**Sign in & push** / Push later), offline (queued); **Commits** history, **Compare with now**, **Restore this version** (Undo); branch list, **New branch** (start point, bring or leave changes, publish now), unpublished branches (**↑ Publish**); switching with uncommitted changes (bring / stash / discard); **pull conflicts resolved in Funnel**: per field (Keep mine / Use theirs / custom value), readable blocks, or the 3-pane merge editor, Abort pull | ✅ | 21–28 |
| **Settings › Accounts**: sign in to GitHub, GitLab (also self-hosted), Bitbucket Cloud and **Bitbucket Server / Data Center** (server URL checked as you type, HTTP access token sent as a bearer token, Data Center repositories in Open from Git, pull requests opened on the server) with a personal access token (browser sign-in once an OAuth client id is set, see below); Connected / Token expired / Signed out, Sign out and Remove (each asks first; the token is deleted at once, no Undo), expired banner; tokens in the OS keychain (service `funnel`), checked on start-up | ✅ | 21.1–21.9, 21.1b |
| **Load test** for one REST or gRPC request (ghz/oha style, Funnel's own engine): stop after N calls or N seconds, concurrency, rate limit, ramp-up, gRPC connections, timeout, a CSV data file (columns become `{{variables}}`, one row per call), pass limits (p95, error %). Paste a `ghz` / `oha` / `hey` command to fill the form; the equivalent command updates as you edit. Live requests/s, p50/p95/p99, errors and per-second charts; report with summary, histogram, percentiles, status codes and top errors. Load tests are YAML in `workspace/tests/load/`; reports in `load_runs.jsonl` | ✅ | 19–20 |
| **Settings › About & updates**: version, Stable/Beta badge, author and links, the update status card (up to date · checking · downloading with progress, Pause / Skip this version · paused · ready to restart · ready while a load test runs → **Restart when the test finishes** · failed / damaged → Try again or Download from funnel.app · offline, silent), what's new from the release notes, Check automatically, Download in the background, Channel, Version details with Copy. Elsewhere: status-bar chip (downloading %, paused, failed, Update ready · Restart), amber dot on Settings, Help › Check for updates… and Restart to update; after the restart "Updated to …" once, with your tabs and unsaved edits back | ✅ | 37.1–37.6 |
| **Export reports** of a load test or a functional (scenario) run: **Export PDF** in the report header saves an A4 PDF in one click (⇧⌘E); ▾ adds **JSON** (for CI and comparing runs), **CSV** (one row per request: `time_ms,step,status,latency_ms,bytes,error`) and **Copy summary** for chat. Also from right-click on a run in Recent runs and ⌘K "Export report". The Save dialog opens in Downloads (then the folder used last) with `Funnel Report - <Feature> - <Name> - <YYYY-MM-DD HHmm>`; files are written in the background ("Generating report…"), then a "Report saved" toast offers **Open** and **Show in Finder** (Windows: Show in folder), or **Try again** after a failure. The PDF is white and vector (krilla): the Funnel mark in the header, `Generated by Funnel <version> · FUNXD · <computer>` and "Page X of Y" in the footer, FXD marks repeated over every page (64 px, rotated −24°, 3.5% opacity) behind the content, the verdict with a plain reason, target and pass limits, summary, histogram, percentiles, throughput and p95 over time, status codes, top errors, config and the **command to repeat this test** (`oha` for REST, `ghz` for gRPC, complete with headers and the body inline, never cut: a long one continues on the next pages with line numbers, "(continued)"); a scenario run shows its steps, the failed check and the variables used. `mask_secrets` hides `Authorization`, `Cookie`, `X-Api-Key`, the Auth tab's values, environment secrets and JSON or form fields named password / secret / token / api_key / code as `••••`; the PDF, the JSON and the command panel on the load test page all go through it, and environment values are never listed (only the environment's name and variable names). Every call of a load run is kept for the CSV in `load_calls/` next to `load_runs.jsonl` | ✅ | 20–20.3 |
| Scenarios (flow map), multi-step scenario load test, Jev AI (✦ Suggest commit message) | v1.1 / v2 (from the release plan) | 13–16, 18, 29–30 |

### Windows

The same app and the same screens as on macOS (design: `design_handoff_funnel_windows/`). What differs is kept in one module, [`platform.rs`](crates/funnel-desktop/src/platform.rs):

- **Title bar**: Funnel draws it (decorations off): the F-funnel mark, menus, breadcrumb, environment chip and — ☐ ✕ on the right (Close turns red). Drag it to move, double-click to maximize or restore; Win+←/→ snaps; the edges and corners resize. Windows 11 adds the rounded corners and shadow.
- **Shortcuts** read `Ctrl+K`, `Ctrl+↵`, `Ctrl+E`, `Del`; no ⌘ ⌥ ⇧ anywhere. **File › Exit** (`Alt+F4`) and **File › Settings…** (`Ctrl+,`).
- **Wording**: `user@HOSTNAME` as Windows names the computer, secrets in **Windows Credential Manager**, **Show in Explorer**.
- **Folders**: `%APPDATA%\Funnel` for data, `%USERPROFILE%\funnel-workspace` for the workspace.
- `Funnel.exe` carries the icon and version info; it opens without a console window.

To check the Windows look on a Mac: `FUNNEL_PLATFORM=windows` with a `--features screenshot` build (debug builds only).

## Scripts

The **Scripts** tab takes the body of a Go function. It is built with the `go` on your computer ([go.dev/dl](https://go.dev/dl)) and the built program is reused until the script changes. The whole standard library works; common packages (`fmt`, `strings`, `time`, `json`, `hmac`, `sha256`, `base64`, …) need no `import`, others go in an `import` at the top. Other modules can't be used.

```go
// Pre-request: runs before {{variables}} are filled in
pm.Environment.Set("request_id", pm.UUID())            // saved to the active environment
pm.Variables.Set("page", 2)                            // this send only
pm.Request.Headers.Upsert("X-Request-Id", "{{request_id}}")
pm.Request.Body = strings.TrimSpace(pm.Request.Body)   // Method, URL, Headers and Body can change

// Post-response: runs after every response
pm.Test("status is 200", func(t *pm.T) {
	t.Equal(200, pm.Response.Code)
	t.Contains(pm.Response.Text(), "token")
})
pm.Environment.Set("token", pm.Response.Get("data.access_token"))
fmt.Println(pm.Response.Time)                          // the Console in the response's Tests tab
```

- If a pre-request script doesn't compile, panics or takes over 30 s, nothing is sent; the Tests tab names the line.
- `pm.Request` in a pre-request script is the request as written; `pm.Variables.ReplaceIn(text)` fills in the variables, e.g. to sign a body. A Form or Multipart body can't be replaced.
- Scripts are saved in the collection, so Git shares them, and they are **not sandboxed**: they run with your rights. A script that wasn't written on this computer is shown first and runs only after **Allow and send**. Approvals are kept in the data folder (`trusted-scripts.json`), never in the workspace.
- JavaScript in an imported Postman collection isn't converted.

## Architecture (clean architecture)

```
crates/
├── funnel-domain          Entities + pure rules. No IO, no async, no UI.
│                          Request, Collection, Environment, History, {{variable}}, URL↔params, header diff,
│                          changes in plain words (what changed per request / test between two versions)
├── funnel-application     Use cases + ports (traits). Depends only on the domain.
│                          RequestService, ImportService (cURL/JSON/.proto), EnvironmentService, HistoryService,
│                          GitService (behind the GitPort trait)
├── funnel-infrastructure  Adapters that implement the ports.
│                          reqwest (HTTP), tonic + prost-reflect + protox (gRPC), tokio-tungstenite (WS),
│                          YAML/JSON files, keyring (OS keychain), the `git` command (GitCli)
└── funnel-desktop         Presentation (egui) + composition root (main.rs).
                           state/ · ui/{theme,kit,shell,views,dialogs} · controller/ · actions.rs
```

Dependency rule: `desktop → infrastructure → application → domain`, and **the domain knows nothing about the other layers**. Inside the desktop crate:

- **Views** (`ui/views`) only draw the UI and send an `Action`. They never call services or do IO.
- The **controller** (`controller/`) is the only place that runs use cases and async work (tokio). Results come back through a channel and then trigger `ctx.request_repaint()`.
- **`ui::kit`** holds the reusable widgets from handoff §04: primary/secondary buttons, status banner, segmented control, toggle, key–value table, code editor, empty state. Every colour and font comes from `ui/theme.rs`, matching the design tokens.

## Running

Requires Rust stable (1.80+). The `Makefile` wraps the usual commands; `make` lists them:

```bash
make run        # run the app (release)
make dev        # run with throw-away data in ./.funnel-dev
make check      # rustfmt + clippy + tests, like CI
make test-live  # live HTTP / gRPC / WebSocket / reflection tests
make e2e        # every feature in the real app, scripted (299 cases; `make e2e-offline` without internet)
make reflect ADDR=localhost:8081   # list a gRPC server's services
make mac        # Funnel.app for any Mac → dist/Funnel-<version>-macos.zip
make windows    # Funnel for Windows → dist/Funnel-<version>-windows-x64.zip (from a Mac too)
```

Or with cargo directly:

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
| Collections, test suites, imported protos (YAML, `.proto`, `.binpb`, safe to put in Git) | `<workspace>/collections/`, `<workspace>/tests/`, `<workspace>/protos/` — `<workspace>` is `<data>/workspace` unless you choose another folder in Settings |
| Environments (no secrets) · History · Test reports · Settings · upload paths outside the workspace | `<data>/environments.json` · `history.jsonl` · `test_runs.jsonl` · `settings.json` · `local-paths.json` |
| Secret values | macOS Keychain / Windows Credential Manager |

`<data>` is `~/Library/Application Support/app.Funnel.Funnel` on macOS and `%APPDATA%\Funnel` on Windows. On Windows the default workspace is `%USERPROFILE%\funnel-workspace` instead of `<data>/workspace` (an existing `%APPDATA%\Funnel\Funnel\data` from an older build keeps being used).

### Sharing with a team through Git

The **workspace** folder holds everything worth sharing: collections, test suites, imported protos and the environment *names* (`environments.yaml`, written automatically, never with values), as YAML.

**The YAML stays short and reviewable.** A value that is the default (an enabled header, `follow_redirects: true`, no auth, an empty list…) isn't written; requests, folders and test steps are separated by a blank line; test steps and load tests name the request they use (`request_name: POST Create session`, for people — Funnel goes by the id); a load test's end is plain YAML (`stop: { requests: 1000 }`). Files written by older versions still open, and are rewritten in the new form the next time they're saved (the Git panel lists that as "Reformatted · nothing in it changed"). When Connect starts a new repository it adds a `.gitattributes` that keeps LF line endings on every computer, so a teammate on Windows with `core.autocrlf` doesn't see every line as changed.

**The YAML never contains a path from your computer.** Paths inside the workspace are written relative to it. A `.proto` outside the workspace is copied as it is into `protos/<name>/`, with the files it imports and their folders, so the requests work on every machine and Git shows readable diffs (on import, and for older collections when Funnel opens); the same files reuse that folder, other ones get `protos/<name>-2/`. Only when the files have no folder in common is one `protos/<name>.binpb` written instead. A server's schema (Import › From a running server) is kept outside the workspace until you click Apply, then stored as `protos/reflected/<server>.binpb`, never over a different one. Re-import after changing a `.proto`; older `.binpb` files keep working. A file chosen for a multipart upload outside the workspace is remembered only on this computer (`<data>/local-paths.json`); teammates pick their own.

Everything happens in the **Git** section (rail, or `⎇` in the status bar). Funnel runs the `git` installed on the computer. HTTPS remotes on a server with an account in **Settings › Accounts** use that account's token (sent through the environment, never written to a file or the command line); everything else uses the computer's own sign-in (SSH key or credential manager). Git is never allowed to ask for a password. Install Git from [git-scm.com](https://git-scm.com/downloads) if the Git page says it's missing.

1. **Connect** (Git › Connect…, or File › Connect Git repository…). Pick the folder (the current workspace by default) and, optionally, paste the repository URL from GitHub, GitLab or Bitbucket. The dialog says what will happen before it does it:
   - the folder isn't a repository yet → `git init` (branch `main`) and the URL becomes `origin`;
   - the folder has no collections or tests yet and a URL is given → the team's repository is checked out into it (this is how a teammate joins);
   - it's already a repository → only the remote is added or changed.
   Choosing a folder other than the workspace switches the workspace to it (and offers to copy your collections, as in Settings).
2. **Changes** lists what changed since the last commit per request, test, collection or environment list — `M POST Create session · Header X-Client changed` — and the work area shows the readable diff (or **Raw file**). **Discard** puts one item back as in the last commit; Undo brings it back. Only files in the workspace are committed, even if other files in the repository are changed.
3. Write a message and **Commit** (⌘↵), or **Commit & Push** from the `▾` menu. If Git doesn't know your name and email yet, the panel asks once (saved in this repository only).
4. **↓ Pull** / **↑ Push** show how many commits each way; Funnel checks the remote every 5 minutes. A push the remote rejects shows **PUSH REJECTED** with **Pull & push**; one that needs a sign-in keeps the commit and offers **Sign in & push**; offline, the push waits and runs when the remote is back. A pull that changes the same lines as yours opens the conflict view: pick **Keep mine** / **Use theirs** / a custom value per field, or use the merge editor (**Raw file**), then **Finish merge** — or **Abort pull** to go back. A pull that would overwrite uncommitted edits stops and says so.
5. **`⎇ main ▾`** lists local and remote branches: **Switch**, **↓ Checkout** a teammate's branch, or **+ New branch from main…** (name, start point, bring or leave your changes, publish now). With uncommitted changes, switching asks: bring them, stash them (they come back when you return to that branch) or discard them. A branch only on this computer shows **↑ Publish**.
6. **Commits** shows the history (`↑ not pushed` on local ones); a commit lists what it changed in the same plain words, with **View diff** per item, **Compare with now** and **Restore this version** (as uncommitted changes, with Undo).

**Open from Git** (the second tab of Connect) downloads a team's collection into a new folder and makes it the workspace: pick a repository of a signed-in account (ones with Funnel files first) or paste a URL. Afterwards Funnel asks for the environment values the collection needs (or **Import values…** from a `.env`).

**The repository card** (top of the Git panel, 22.5–22.8): `GitLab team/shop ▾` opens the repository menu — **Switch repository** (workspaces on this computer; uncommitted changes ask **Commit · Stash · Cancel** first, and stashed changes come back when you return), **Open from Git (clone)…** (⇧⌘O / Ctrl+Shift+O), **Change remote URL…** (same repo, new address), **Copy remote URL**, **Open on GitLab ↗**, **Disconnect from this folder…**. When up to date it says "✓ Up to date with GitLab"; Pull and Push show a count only when there's something to move; the footer names the account ("● imam · fetched just now"). **File › Open Recent** lists the last 8 workspaces.

**Signed out** (22.7): the repository stays connected and you can still commit. The card shows SIGNED OUT with **Sign in to GitLab**, Pull / Push / Fetch are off and auto-fetch pauses; the status bar says "signed out" and "○ Signed out · host · Sign in".

**Disconnect** (22.9): Funnel stops syncing the folder; `.git` and the remote stay on disk and nothing is deleted on the server. The Git tab goes back to Connect, which offers **Reconnect to team/shop?**.

**Readable changes** are the default (22.5): a new environment shows its name and its variables (names only, `SECRET` for secrets); **Raw file** hides Git's headers and shows numbered, coloured YAML. The commit box suggests a message from the changes ("Add Local dev environment"; "Suggested · edit if you like"); an empty message can't be committed.

**Signing out really stops push and pull.** When a server has an account in Funnel that is signed out or expired, Git is run without the computer's saved passwords (Keychain, Git Credential Manager), so a push asks to sign in instead of quietly using an old password. Servers without an account in Funnel keep using the computer's own sign-in.

**Accounts.** Settings › Accounts › **+ Add account**: choose GitHub, GitLab or Bitbucket (cloud or a self-hosted URL) and paste a personal access token (GitHub `repo, read:user`; GitLab `read_repository, write_repository`; Bitbucket an API token). For **Bitbucket Server / Data Center** pick Bitbucket › *Bitbucket Server / Data Center*, type the server URL (Funnel checks it as you type and shows the version) and paste an HTTP access token with *Repository write* (Create token ↗ opens the right page); remotes such as `https://host/scm/PROJ/repo.git` and `ssh://git@host:7999/proj/repo.git` both work. Company certificates installed on the computer are trusted. **Sign in with browser** (OAuth device flow) turns on once an OAuth app's client id is set: fill it in [`crates/funnel-infrastructure/src/oauth_apps.rs`](crates/funnel-infrastructure/src/oauth_apps.rs) or build with `FUNNEL_GITHUB_CLIENT_ID=… FUNNEL_GITLAB_CLIENT_ID=… make mac`. Until then the dialog explains it and uses a token.

Teammates get the team's environments and variable **names** (from `environments.yaml`) with empty values: the Env page shows "N to fill" and a **To fill** banner, and **Fill in now** puts the cursor in the first empty value. Values and secrets never leave a computer.

**While Git works.** Autosave waits while a commit, pull, switch, new branch or clone changes the workspace, and while a merge is open, so nothing Funnel writes can undo what Git wrote. Edits made meanwhile in open tabs are kept and saved on top of the new version; an edit made meanwhile to the old version elsewhere (a rename in the tree) is left out, with a toast. Git work that runs right away (discard, restore, finish or abort a merge, Undo) waits for a running operation. Quitting while a merge holds unsaved edits asks first; quitting while Git changes the workspace lets it finish (up to 20 s). Opened in the middle of a merge, conflicted collections show your version until the merge is finished.

Changes made outside Funnel (a `git pull` in a terminal, an editor) show up when you come back to the window; **Reload workspace** (File menu or ⌘K) re-reads the collections.

Environment variables for development:

- `FUNNEL_HOME=/some/folder` puts all data in one folder (portable).
- `FUNNEL_WORKSPACE=/repo/api` sets the workspace folder and overrides the one chosen in Settings.
- `FUNNEL_SECRETS=memory` keeps secrets in memory only (testing, does not touch the keychain).

## Building for macOS, Windows, and Linux

**macOS** (universal: Apple Silicon + Intel, macOS 11 or later):

```bash
./scripts/build-macos.sh
# → dist/Funnel.app and dist/Funnel-<version>-macos.zip  (Funnel/Funnel.app + "Read me first.txt")
```

The script builds both architectures, joins them with `lipo`, signs the app ad-hoc and zips it with `ditto` (which keeps the signature intact). Copy the `.zip` to the other Mac (AirDrop, drive, chat), unzip it and move `Funnel.app` to Applications. Both zips carry a **Read me first.txt** (`packaging/macos/README.txt`, `packaging/windows/README.txt`) with *About Funnel*, the first-launch steps and where data lives; the build fills in the version.

The app is not notarized by Apple, so the **first** launch on another Mac needs one of these:

- System Settings › Privacy & Security › **Open Anyway** (after a blocked launch; the only way on macOS 15 and later), or
- On macOS 14 and earlier: right-click `Funnel.app` › **Open** › **Open**, or
- In Terminal (when macOS says the app "is damaged"): `xattr -dr com.apple.quarantine /Applications/Funnel.app`

After that it opens normally. Each Mac keeps its own data (collections, environments, history) in `~/Library/Application Support/app.Funnel.Funnel`; secrets go to that Mac's Keychain. To bring collections and tests along, copy the `workspace` folder or keep it in a Git repo and point `FUNNEL_WORKSPACE` at it.

**App icon.** The F-corong mark (an F that narrows like a funnel, with the amber result underneath) is drawn from one definition in `crates/funnel-desktop/src/ui/brand.rs`: the About page logo, the window icon, and the packaged icons `packaging/macos/Funnel.icns`, `packaging/windows/funnel.ico` (embedded in `Funnel.exe` by `build.rs`), and `packaging/linux/funnel.png`. After changing the mark, run `make icons` (macOS, needs Pillow) and commit the files.

**Windows** (x64, Windows 10/11):

```bash
make windows
# → dist/Funnel-<version>-windows-x64.zip  (Funnel/Funnel.exe + "Read me first.txt")
```

- On a **Mac or Linux** this cross-compiles with MinGW-w64 (`brew install mingw-w64`, or `apt install mingw-w64`) via `scripts/build-windows.sh`.
- On **Windows** it runs `scripts/build-windows.ps1` (needs Rust and the Visual Studio Build Tools, "Desktop development with C++"). Without `make`: `powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1`.

**Linux** (x64 / arm64):

```bash
make linux
# or: ./scripts/build-linux.sh
# → dist/Funnel-<version>-linux-x64.zip and dist/Funnel-<version>-linux-x64.tar.gz
```

The script builds the release binary, packages it alongside `funnel.desktop`, `funnel.png`, and a **Read me first.txt** into both `.zip` (used by Funnel's built-in updater) and `.tar.gz`. Run `./funnel` directly without installation, or install it to `~/.local` for desktop menu integration.

### Updates

Funnel checks for a new version at launch and every 6 hours (Settings › About & updates, or Help › Check for updates…). It reads a signed `latest.json`; the Beta channel reads `latest-beta.json` as well and takes whichever version is newer, so Beta also gets Stable releases from the update endpoint; a beta build switched to Stable is offered the Stable version to go back to (only with **Download**, never in the background), downloads the installer in the background (resumable with HTTP Range, Pause / Resume), checks its sha256 and unpacks it next to the app's data. **Restart now** keeps the open tabs and unsaved drafts, quits, and a small helper swaps in the new `Funnel.app` / `Funnel.exe` and opens it again. A manifest that isn't signed with this build's key is ignored; a damaged download is removed; being offline is silent.

Releasing (once): `cargo run -p funnel-infrastructure --bin funnel-release -- keygen ~/funnel-release.key` prints the public key. Keep the key file out of Git. In the repository's Actions settings set `vars.UPDATE_REPO` (a **public** repo whose releases serve the files; this repo can stay private), `vars.FUNNEL_UPDATE_PUBKEY` (the printed key), `secrets.FUNNEL_UPDATE_SECRET` (the key file's contents) and `secrets.UPDATE_REPO_TOKEN`. Then each release is a tag on the right branch: **Stable** is a `vX.Y.Z` tag on a commit in `production`, **Beta** a `vX.Y.Z-beta.N` tag on a commit in `stagging` (`git tag -a v1.3.0 -m "- What changed"` then `git push origin v1.3.0`). A tag anywhere else, or a version that doesn't match its branch, stops the workflow before anything is built. The app is built with the tag's version. [`.github/workflows/release.yml`](.github/workflows/release.yml) builds both installers, writes and signs the manifest with the tag message as release notes, and publishes the installers before the manifest. A local build without `FUNNEL_UPDATE_PUBKEY` can't verify updates, so it never installs one. `FUNNEL_UPDATE_URL` / `FUNNEL_UPDATE_PUBKEY` set at run time override the built-in endpoint and key (a mirror, tests).

`Funnel.exe` is a single file with no installer and needs no extra DLLs. Copy the zip to the Windows PC, unzip it anywhere and run `Funnel.exe`. It is not code-signed, so the first launch may show SmartScreen's "Windows protected your PC": click **More info › Run anyway** (once).

The workflow [`.github/workflows/build.yml`](.github/workflows/build.yml) runs fmt + clippy + tests on macOS and Windows for pull requests into `uat` (run them locally before that). Run by hand (**Actions › build › Run workflow**), it also uploads the macOS and Windows zips as artifacts (**Actions › build › Artifacts**: `Funnel-macos-universal`, `Funnel-windows-x64`); releases are built by `release.yml` from a tag.

## End-to-end checks and screenshots

`make e2e` runs every feature in the real app: 467 scripted cases covering requests (REST, gRPC, WebSocket, cancel, Production confirm), every import format, collection editing, drag & drop and Undo, keyboard shortcuts, History, Tests, and sharing a workspace through Git (switch, restart, `git clone` on a "second machine", shared environment names, no machine paths in the YAML, reload after a pull) and the Git panel against a local remote (connect, commit & push, a teammate joining, discard + undo, pull that stops on uncommitted edits, pull that merges, branches, commits) the whole Git flow against local remotes and a stand-in GitLab (`-k flow`: sign in with a token, sign out / remove (asked first, no Undo), repositories listed Funnel-first, push rejected → Pull & push → conflict → abort or resolve per field → push, new branch leaving changes and publishing, switching with stash, unpublished branches, discard confirm, restore + Undo, open from Git + fill values, offline queue, sign-in needed, Bitbucket Data Center sign-in and repositories, each with the Mac and the Windows look) and load tests against a local server (form from an oha command, a full run with statuses and pass/fail, Stop, and gRPC online). A whole user journey runs against a real Git server over HTTP that wants the token (`-k journey`): sign in, connect with the GitLab card, commit & push, sign out (the push asks to sign in even with a password saved on the computer), sign in & push, change repository to another remote, open another project, Open Recent, disconnect, sign out — with both looks. Long Git work and odd input (`-k hardening`): a clone says it is working in its dialog (only there; once hidden, in the status bar) and can be hidden, a server that never answers makes Git give up after a minute (HTTPS) with a plain message, a clone that ends doesn't close another dialog or move a running test's workspace (it offers Open), and a URL with `%` before a non-ASCII letter doesn't crash — with both looks. Report export (`-k report`): a load test against a local server exported as PDF (file name, `%PDF`), JSON (verdict, numbers, limits), CSV (one row per request) and the chat summary, the command to repeat it complete with its secrets masked (also in the load test panel), and a functional run as a Scenario Test report. Capture (`-k capture`): a login's token saved and used by the next request, a failed response and a missing path keeping the old value, selecting text in the response (a drag, Cmd+A), a header into a new variable, right-click Capture to variable… (once and as a rule), Capture on every send without duplicates, and only the rule (never the token) in the workspace files. Environment files (`-k envfile`): export .env with and without secrets, JSON, a password-locked export, importing it back with a wrong and the right password (from the Env menu and from Import…), passwords that don't match or are too short, and JSON refusing a lock. Open from Git's branch list (`-k branch`): a pasted address, a local folder and a private repository with the token list branches (default first), another branch opens, an unreachable address falls back to typing, and a newer address wins over a slow answer. App updates against a local update server (`-k update`): a copy in a place it can't replace itself (read-only on macOS, inside a zip on Windows) asking to be moved, up to date, offline (silent), a manifest signed with another key (ignored), background download with Pause / Resume (Range, also Pause then Resume at once), a dropped connection resumed, a damaged download removed, Skip this version, Beta channel, the check at launch, Restart now swapping the installed app, tabs and "Updated to …" after the restart (once), an update that didn't finish, and Restart when the load test finishes. The window opens the way it was left (`-k layout`): closed folders stay closed, the request/response divider stays where it was dragged, keeps each pane at least 320 px, and double-click puts it back; with the response below (View › Response below) its divider drags up and down, is kept on its own and leaves the response 160 px. Races are covered too (`-k race`): editing, renaming, restoring and quitting while a slow pull or an open merge holds the workspace, and opening the app in the middle of a merge — with both looks. Collections that fold, Reload schema from server, History's limits and a collection from a newer Funnel (`-k audit`): fold from the header and after a restart, Collapse / Expand all, a `.proto` read again, a folder with no server schema, a server that is down, no address, reload from a running server, a typed-in `Authorization` hidden in History, a 3 MB body kept shorter, History that can't be saved, and a collection a newer version wrote left out while the others open. Each case uses its own temporary data folder; failures print the app state and keep the folder for inspection. Negative and edge cases cover every feature too (run with `-k edge`): bad URLs, closed ports, 500/204/HTML/3 MB/redirect responses, timeouts, gRPC type mismatches, broken or empty imports, empty and duplicate names, Production cancel, deleted requests in history and tests, load tests that can't start or can't connect, Git without a message/remote/valid branch/Git installed, and a workspace in a new folder; and deeper flows (`-k deep`): a token captured in one test step and used by the next, iterations, response-time checks, rich cURL (`-u`, `-F`, `--data-raw`, unknown flags), a Windows `.env` with quotes and comments, secrets kept out of History, load-test rate limit / ramp-up / data rows, Unicode and very long names, a workspace path with spaces and Ü, Undo of a folder, Git renames and deletes, and Alt+F4 on Windows — each flow once with the Mac look and once with the Windows look (`FUNNEL_PLATFORM=windows`).

```bash
make e2e                              # all cases (needs internet)
make e2e-offline                      # only the cases without network
python3 scripts/e2e.py -k delete      # only matching cases
```

It opens real windows for a few seconds each, so leave the machine alone while it runs. It is not part of CI (it needs a desktop session).

The same scripted mode takes screenshots for comparing with the mockups:

```bash
make screenshot SCRIPT=sample,tab:1,send OUT=shot.png
```

Steps (one per second; `FUNNEL_WAIT` adds time before the shot): `sample`, `send`, `history`, `env`, `settings`, `general`, `tests`, `git`, `palette`, `import`, `importfile:PATH`, `pastefile:PATH`, `server:HOST:PORT`, `servertls`, `waitserver` (until reflection finishes), `apply`, `tab:N`, `new`, `newin:http|ws|folder`, `envname:NAME`, `delete`, `confirm`, `undo`, `resend`, `addtest:N`, `failcheck`, `runtest`, `workspace:PATH`, `confirmws`, `nocopy`, `reload`, `key:[cmd+]KEY`, `click:X:Y`, `rclick:X:Y`, `hover:X:Y`, `drag:X1:Y1:X2:Y2`, `draghold:X1:Y1:X2:Y2` (not released), `moveto:REQUEST:COLLECTION`, `multipart:PATH`, `newcol`, `close`, Git: `gitconnect`, `giturl:URL`, `gitconfirm`, `gitwho`, `gitmsg:TEXT`, `gitcommit`, `gitcommitpush`, `gitpush`, `gitpull`, `gitfetch`, `gitrefresh`, `gitsel:N`, `gitraw`, `gitdiscard`, `gitcommits`, `gitchanges`, `gitopencommit`, `gitbranches`, `gitbranch:NAME`, `gitswitch:NAME`, `gitcheckout:NAME`, `gitwait` (until Git is done), Git flow: `gitaskdiscard`, `gitdiscardok`, `gitpullpush`, `gitswitchmode:bring|stash|discard`, `gitswitchok`, `gitnewbranch`, `gitbranchset:NAME[+leave][+publish][+start=N]`, `gitbranchok`, `gitchoose:FILE:BLOCK:ours|theirs|both|custom=TEXT`, `giteditor`, `gitreadable`, `gitfinish`, `gitabort`, `gitselcommit:N`, `gitrestore`, `gitcompare`, `gitpushlater`, `gitsigninpush`, `gitclonetab`, `gitclonefrom:PROVIDER`, `gitcloneurl:URL`, `gitclonefolder:PATH`, `gitclone`, `gitremote:PROVIDER:owner/repo`, `fillenv:VAR=VALUE`, `fillenvsave`, accounts: `accounts`, `signin:PROVIDER[:SERVER]`, `signintoken:TOKEN`, `signinstart`, `signindone`, `signinagain`, `signout:N`, `removeacct:N`, `acctok`, `seturl:URL`, `kvjson:on|off`, `kvjsonfile:PATH`, `pastetext:PATH`, `systemlight` (the OS switching to Light Mode), `setaddr:ADDR`, `setmsgfile:PATH`, `timeout:SECS`, `noredirect`, `renameto:NAME`, `newenv`, `newvar`, `newtest`, `clearhistory`, `deletecol:NAME`, `loaddata:PATH`, `deleteload`, `protofolder:PATH`, `capture:STEP:VAR:PATH`, `asserttime:MS`, `iterations:N`, `renamecol:OLD:NEW`, `renamereq:NAME`, `deletefolder`, `deleteallenvs`, `dotenvfile:PATH`, `key:alt+KEY`, load tests: `newload:N`, `loadcmd:COMMAND`, `runload`, `stopload`, `loadconfig`, `loadwait` (until the run ends), `protofile:PATH`, `reloadschema`, `reloadfolder:NAME`, `foldcol:NAME`, `foldall`, `unfoldall`, `search:TEXT`, `dump` (writes `state.txt` in `FUNNEL_HOME`).

## Known MVP limits

- gRPC: unary only. Streaming methods are imported but cannot be sent yet. Validation rules declared in the proto (`buf.validate` / `protoc-gen-validate`) are not enforced client-side; the server still applies them.
- On macOS the menu lives inside the window (not the system menu bar) and the app is not code-signed. Gatekeeper will ask for confirmation on first launch.
- Request timing shows "connect + first byte" and "download". reqwest does not expose separate DNS/TLS times.

Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License, see `crates/funnel-desktop/assets/fonts`).
