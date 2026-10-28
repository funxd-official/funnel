# Handoff: Funnel — desktop API client (gRPC · REST · WebSocket) in Rust + egui

## Overview
Funnel is a desktop API client in the spirit of BloomRPC / Postman. One app to:
- send **gRPC (unary + streaming)**, **REST/HTTP** and **WebSocket** requests,
- organise them in **Collections** with **Environments** and **History**,
- chain requests into **Scenarios** (multi-step flows that pass values between steps, with branches/conditions),
- run scenarios as **Tests** (functional reports) and **Load tests** (ghz/oha-style),
- store collections as **YAML in Git** (secrets never committed), and
- get optional help from an AI assistant (**Jev**).

Target stack: **Rust + egui/eframe** (immediate mode), dark theme, desktop (macOS / Windows / Linux).

## About the design files
The files in this bundle are **design references created in HTML**. They are prototypes that show the intended look and behaviour. They are **not production code to copy**. The task is to **recreate these designs in Rust with egui**, following egui idioms (panels, widgets, `Painter`). Do not embed a webview.

Open any `.dc.html` file directly in a browser (it needs `support.js` next to it). Start with `Funnel UI.dc.html` (the index).

Design notes and screen descriptions inside the files are written in **Indonesian**. All **UI copy is English** and final. Use it verbatim.

## Fidelity
**High-fidelity.** Colours, type, spacing, copy and states are final. Recreate them as closely as egui allows. Small deviations are acceptable where egui's text layout differs from the browser, such as sub-pixel font metrics.

## Files
| File | Contents |
|---|---|
| `Funnel UI.dc.html` | Index: global UI rules, links to all parts |
| `Funnel 1 - Start - Request.dc.html` | Screens 01–09: first run, import, request workspaces |
| `Funnel 2 - Data - Scenario.dc.html` | Screens 10–16: history, environments, scenarios |
| `Funnel 3 - Tests.dc.html` | Screens 17–20: test report, load tests |
| `Funnel 4 - Git.dc.html` | Screens 21–28: Git connect, changes, commits, branches, pull, conflicts |
| `Funnel 5 - AI- Manage - App.dc.html` | Screens 29–37: AI, delete/undo, activity, menus, settings, about |
| `Funnel 6 - States.dc.html` | Screens 38–43: loading, errors, offline, empty states |
| `Funnel Prototype.dc.html` | Clickable flow: import → send → scenario → run → report |
| `Funnel Handoff.dc.html` | Visual token sheet, component → egui map, release plan, theme.rs |
| `support.js` | Runtime needed to open the HTML files (not part of the product) |

Every screen is a fixed **1280 × 800** app window. Each screen has an `id` (`s01`…`s43`) and a `data-screen-label`.

## Global layout (identical on every screen)
```
┌────────────────────────── Title bar 40 ───────────────────────────┐
│ ●●● Funnel  File Edit View Run Help │ breadcrumb … [⌘K search] [● Staging ▾] │
├──────┬──────────────┬──────────────────────────────────────────────┤
│ Rail │ Sidebar 264  │ Tab bar 34                                   │
│  64  │ (Settings:   ├──────────────────────────────────────────────┤
│      │  220)        │ Work area (per screen)                       │
├──────┴──────────────┴──────────────────────────────────────────────┤
│ Status bar 26: left status · ⎇ branch · user@hostname · shortcuts │
└────────────────────────────────────────────────────────────────────┘
```
- **Nav rail (64)**, top to bottom: Collections, Tests, History, Env, Git. Settings and the account avatar ("IH") sit at the bottom. Each item has an 18 px line icon over a 10 px label. The active item has a 2 px accent bar on the left, a 32×28 icon tile in `#232427` with radius 6, and the icon in accent colour.
- **Sidebar**: Search + one primary **+ New** button at the top. Content depends on the active rail section. Rows are 28–30 px; the selected row uses `#232427`.
- **Tab bar (34)**: open items only (request, scenario, test report, load test, env being edited). Each tab is badge + name. The active tab has `#141516` and a 2 px accent top inset in the badge colour. ● means unsaved. × appears on the active tab or on hover. A single click opens a preview tab (italic) and editing pins it. `+` opens a new request; `⋯` gives Close others / Close saved / Close all. History, Git and Settings are **never** tabs.
- **Status bar (26)**, 11 px: left = current status. Right = `⎇ main` (or **⎇ Connect Git…** when no repo), `imam@imam-macbook` (signed-in user @ device hostname), then shortcuts (`⌘↵ send`, `⌘K commands`, `⌘E switch env`, `? shortcuts`).
- **Environment chip** (title bar): coloured dot plus name. Staging = accent. Production shows protection (confirm before sending).

## Global UI rules
1. Only **one primary (accent) button per area**. Everything else is secondary (1 px `#3a3c40` border).
2. Inputs always have their label **above** (11 px, muted).
3. **Status banner pattern** everywhere: `[LABEL in status colour, mono 600 12] [plain sentence] [meta, mono 11.5 muted] [one action, accent] [×]`, with padding 10×14 and radius 4. The border is the status colour at 45% and the fill is the status colour at 8%.
4. Protocol badges, mono 600 10 px: GET `#7ccd8e`, POST `#e4ac59`, DEL `#f07f77`, RPC `#c3a5f9`, WS `#3ecce2`, SCN `#e4ac59`, TEST `#7ccd8e`, LOAD `#3ecce2`. The protocol is not repeated in the request bar.
5. Variables render as `{{name}}` in mono + accent.
6. Delete always goes through a confirmation that explains the impact, then shows a toast with **Undo**.
7. Every dialog or overlay has a × close button at the top right.
8. Git and AI are optional. Git shows "Connect" until a repo is linked; the AI ✦ buttons appear only after AI is enabled.
9. A "● N running" indicator appears on the left of the status bar while anything runs; clicking it opens Activity (screen 33).
10. Everything in menus is also reachable from the ⌘K command palette.

## Screens
Descriptions are copied from the design files (Indonesian). The English UI copy is in the HTML.

### Funnel 1 - Start - Request


**Mulai** — Pertama kali membuka Funnel dan memasukkan data.

- **01 · First run** — Belum ada koleksi. Tiga jalur mulai + tempel cURL.
- **02 · Import** — Satu tempat untuk semua format. Funnel mendeteksi jenisnya sendiri, lalu menampilkan preview sebelum import.

**Request** — Mengirim request. Shell sama, area kerja menyesuaikan protokol.

- **03 · Request · gRPC** — Workspace utama. Validasi schema sebelum kirim, status dalam bahasa biasa.
- **04 · Request · REST** — Tab Params / Headers / Body / Auth / Options. Header dari Auth & Body dibuat otomatis dan ditandai "auto".
- **05 · REST · request tabs** — Isi tiap tab di panel kiri layar 04. Headers ada di layar 04.
- **06 · REST · body types** — Tampilan tab Body untuk tiap tipe (JSON ada di layar 05). Content-Type selalu diatur otomatis.
- **07 · Request · WebSocket** — Shell sama; area kerja berubah jadi log pesan + inspector + composer.
- **08 · WebSocket · message filters** — Isi log untuk tiap filter (All ada di layar 07), plus bantuan menulis filter.
- **09 · + New menu** — Dikelompokkan per tujuan, tiap item punya deskripsi singkat.

### Funnel 2 - Data - Scenario


**Data** — Riwayat request dan variabel environment.

- **10 · History** — Request gagal dibandingkan otomatis dengan percobaan yang berhasil.
- **11 · History · response & timing** — Isi tab Response dan Timing di layar 10 (Sent request sudah tampil di sana).
- **12 · Environments** — Matriks variabel; nilai kosong & Production protection terlihat jelas.

**Scenario** — Membuat, mengedit, melihat alur, dan membaca hasil run.

- **13 · New scenario · pick requests** — Klik request sesuai urutan; nomor = urutan langkah.
- **14 · Scenario · List** — Tempat mengedit langkah, termasuk Branch.
- **15 · Scenario · Flow map** — Peta otomatis dari List. Klik ◇ untuk edit kondisi; pilih Path.
- **16 · Scenario · Run result** — Gagal di langkah 4 (timeout), dengan penyebab & aksi berikutnya.

### Funnel 3 - Tests


**Tests** — Jalankan skenario sebagai test (benar/salah) atau load test (kuat berapa user), lalu simpan laporannya.

- **17 · Tests · run report** — Laporan test fungsional: ringkasan, filter, dan detail assertion yang gagal.
- **18 · Tests · load test (live)** — Load test berjalan: config, metrik live, batas lulus, dan step yang paling lambat.
- **19 · Tests · load test config (gRPC)** — Seperti ghz: atur jumlah call, worker, rps, koneksi, dan data per call. Command ghz ikut ter-update.
- **20 · Tests · load test report (REST)** — Hasil gaya ghz/oha: summary, histogram, persentil, status code, dan error teratas.

### Funnel 4 - Git


**Git** — Simpan koleksi sebagai file YAML di repo dan berbagi dengan tim. Secret tidak pernah ikut.

- **21 · Git · connect repository** — Dibuka dari File › Connect Git repository… atau tab Git yang masih kosong. Login hanya untuk push/pull.
- **22 · Git · changes** — Tab Git hanya muncul setelah folder terhubung ke Git (sebelumnya: link "⎇ Connect Git…" di status bar). Perubahan ditampilkan per request dalam bahasa biasa, lalu commit & push. Tombol ✦ Suggest memberi beberapa pilihan pesan commit.
- **23 · Git · commits** — Riwayat commit dengan grafik sederhana. Klik commit untuk melihat isi dan memulihkan versi lama.
- **24 · Git · switch branch** — Klik ⎇ main ▾: branch lokal dan remote dalam satu daftar. Branch remote cukup diklik ↓ Checkout.
- **25 · Git · uncommitted changes** — Kalau masih ada perubahan yang belum di-commit saat pindah branch, user diberi 3 pilihan yang jelas.
- **26 · Git · pull conflict** — Pull menemukan perubahan yang bentrok. Konflik ditampilkan per field dengan pilihan Keep mine / Use theirs, bukan tanda <<<<<<< mentah.
- **27 · Git · conflict · readable** — Gaya sama dengan diff di Changes: per bagian, baris YOURS dan THEIRS berwarna, aksi di bawah blok. Pilihan yang tidak dipakai dicoret.
- **28 · Git · merge editor** — Mode editor kode: Theirs dan Yours di atas, Result di bawah yang bisa diedit langsung. Aksi Accept di atas tiap blok konflik.

### Funnel 5 - AI- Manage - App


**AI assistant** — Opsional, bisa memakai model lokal. Secret disamarkan; perubahan hanya setelah Apply.

- **29 · AI · explain error** — Tombol ✦ Explain di banner error. AI hanya memberi saran; perubahan terjadi setelah user klik Apply.
- **30 · AI · suggestions & settings** — AI muncul sebagai tombol kecil ✦ di tempat yang relevan, bukan panel chat besar.

**Mengelola** — Menghapus dengan aman dan memantau proses yang berjalan.

- **31 · Delete · confirm** — Dipicu lewat klik kanan › Delete atau tombol ⌫. Dialog menjelaskan dampaknya sebelum user memutuskan.
- **32 · Delete · after (Undo)** — Request hilang dari tree, langkah yang memakainya ditandai, dan Undo tersedia 10 detik.
- **33 · Activity** — Semua yang sedang berjalan di Funnel ada di satu tempat. Dibuka dari "● 3 running" di status bar.

**Aplikasi** — Menu bar, isi lengkapnya, dan Settings.

- **34 · Menu bar** — Menu bar ada di dalam window (Windows/Linux); di macOS pindah ke menu bar sistem. Import cukup satu pintu (lihat 02).
- **35 · Menu reference** — Isi lengkap kelima menu. Semua aksi juga bisa dicari lewat ⌘K.
- **36 · Settings** — Dibuka dari tombol Settings di top bar atau ⌘,. Default di sini dipakai tab Options setiap request.
- **37 · Settings · other categories** — Isi halaman kanan untuk tiap kategori Settings lainnya (Requests ada di layar 36).

### Funnel 6 - States


**States** — Loading, error, offline, dan kosong. Semua memakai shell dan banner yang sama dengan layar lain.

- **38 · State · sending** — Selama request berjalan: progres per tahap, tombol Send berubah jadi Cancel (Esc).
- **39 · State · server unreachable** — Server tidak bisa dihubungi: pola banner yang sama, plus daftar hal yang perlu dicek.
- **40 · State · token expired** — Token kedaluwarsa: satu klik menjalankan skenario login dan menyimpan token baru ke environment.
- **41 · State · offline** — Tanpa internet: request ke host remote ditahan, respons terakhir tetap bisa dibaca, push Git masuk antrean.
- **42 · State · other errors** — Error lain memakai banner yang sama: apa yang terjadi, lalu satu aksi utama.
- **43 · State · empty** — Setiap bagian yang kosong menjelaskan isinya nanti dan memberi satu langkah pertama.


## Interactions & behaviour
- **Send** (`⌘↵`): while in flight the button becomes **Cancel** (`Esc`), the response pane shows per-phase progress (Connected → TLS → Request sent → Waiting), and the status bar shows "Sending <name>…" (screen 38). Default timeout is 20 s (Settings › Requests).
- **Schema validation before send** (gRPC, screen 03): invalid fields get an inline banner with the line number and **Auto-fix**.
- **REST auto headers** (04): headers derived from Auth/Body are marked "auto" and are read-only unless overridden.
- **Params ↔ URL** stay in sync both ways (05).
- **Token expired** (40): **Refresh token** runs the "Login & refresh token" scenario, writes the new `{{token}}` to the active env, then resends.
- **Offline** (41): remote requests are paused (localhost still works), the last response is read-only, Git push is queued, and Jev is unavailable.
- **Scenarios**: values are saved from a response (`order_id → {{order_id}}`) and used by later steps. A Branch/condition is a diamond node in the Flow map (15). A run stops at the first failed step and shows the cause plus the next action (16). The run count / iterations are configurable.
- **Load test** (19): you choose Total requests *or* Duration, then Concurrency, Rate limit (rps), Ramp-up (start → end users over N s), Connections and Timeout (gRPC), Data from the request or a CSV data file, Metadata from the request/env, and pass limits (p95, error %). Before starting, a warning shows the estimated number of calls and the target host. The right panel takes a pasted `ghz`/`oha`/`hey` command to fill the form, and shows a live, copyable equivalent command. Funnel uses its **own engine**, not ghz.
- **Git**: collections are stored as YAML. **Environment values and secrets are never committed** (only keys). Secrets live in the OS keychain. Pull conflicts are shown per field (YOURS / THEIRS / custom value, 27) and in a 3-column merge editor (28).
- **Delete** (31–32): a confirmation lists what is affected, then the toast offers Undo for about 10 s.
- **Prototype**: `Funnel Prototype.dc.html` demonstrates the state transitions below.

## State management (suggested)
- `AppState { workspace, collections: Vec<Collection>, envs: Vec<Env>, active_env, history (SQLite), tabs: Vec<Tab>, active_tab, rail: Section, git: Option<RepoState>, ai_enabled, online: bool, activity: Vec<Job> }`
- `Tab = Request{id, dirty, preview} | Scenario{id} | TestReport{run_id} | LoadTest{id} | EnvEdit{id}`
- `RequestState = Idle | Sending{started, phase} | Done(Response) | Failed(ErrorKind)`, where `ErrorKind = Unreachable | Timeout | Unauthenticated | TooLarge | Schema(line)`
- `ScenarioRun { step_idx, results: Vec<StepResult>, vars: Map }`
- Long-running work (requests, runs, load tests, git) runs on `tokio` and reports to the UI through channels, followed by `ctx.request_repaint()`.

## Design tokens
**Colours** (sRGB hex; the HTML uses the oklch equivalents)
| Token | Hex | Use |
|---|---|---|
| bg.chrome | #101112 | title bar, rail, tab bar, status bar, code blocks |
| bg.main | #141516 | work area, active tab |
| bg.panel | #18191b | sidebar, cards, modals |
| bg.input | #232427 | inputs, selected rows |
| line | #2e3034 | all 1 px dividers, active segment |
| line.strong | #3a3c40 | secondary button border, dashed boxes |
| text | #d6d7d9 | primary text |
| text.soft | #a9abaf | inactive sidebar items, code |
| text.muted | #8a8d92 | labels, descriptions |
| text.dim | #5d6066 | captions, placeholders, shortcuts |
| accent | #e4ac59 (hover #ffc573) | primary button, active, variables, warning |
| success | #7ccd8e | OK, Passed, strings in code |
| danger | #f07f77 | errors, Failed, delete |
| info | #3ecce2 | keys in code, charts, running |
| rpc / ai | #c3a5f9 | RPC badge, enums, Jev ✦ |

The primary button has `#141516` text on the accent fill, weight 600.

**Typography**: IBM Plex Sans (UI) and JetBrains Mono (code, URLs, numbers, badges, shortcuts). Bundle both as .ttf (OFL).
title.page 20/600 · title.section 16/600 · title.panel 13–14/600 · body 12.5/400 · small 11–11.5 · caption 10/600 uppercase +0.08em · mono.code 12.5 line-height 1.8 · mono.badge 10/600 · mono.metric 18–20/600.

**Spacing**: 4 · 6–8 · 10–12 · 14–16 · 24. Work-area horizontal padding is 24; panel padding is 14–16.
**Radius**: 3 (buttons, inputs, badges) · 4 (banners, segments, code) · 6 (cards, panels, active rail tile) · 8 (window, modal) · 10 (status pills).
**Shadow**: windows and modals use `0 20px 60px rgba(0,0,0,.5)`. Modal scrim is `rgba(0,0,0,.55)`.
**Minimum window**: 1024 × 640.

## Suggested crates
eframe/egui · egui_dock (tabs) · egui_extras (tables, syntect highlighting) · egui_plot (charts) · egui-snarl (flow map) · egui-notify (toasts) · tokio · reqwest/hyper · tonic + prost-reflect + protox (dynamic proto, reflection) · tokio-tungstenite · hdrhistogram + governor (load test) · gix or git2 · oauth2 (GitHub/GitLab/Bitbucket device flow) · keyring (secrets) · serde_yaml · rusqlite (history, runs) · similar (diff) · nucleo (fuzzy ⌘K) · whoami (user@hostname).

See `Funnel Handoff.dc.html` for the component → egui map with effort estimates, the MVP / v1.1 / v2 split and a starter `theme.rs`.

## Release plan
- **MVP**: request gRPC/REST/WS (03–08), import (01–02), collections + tabs + New (09), environments (12), history (10–11), delete/undo, settings, menus (31–32, 34–37), all states (38–43).
- **v1.1**: scenario list + variables (13–14, 16), test report (17), single-request load test (19–20), activity (33).
- **v2**: flow map with conditions (15), live scenario load test (18), full Git + conflict + merge editor (21–28), Jev AI (29–30).

## Assets
No raster images. Icons are simple 18 px line icons (1.4 stroke) drawn inline as SVG in the HTML; recreate them with `Painter` or use an icon font (e.g. Lucide/Phosphor via egui-phosphor). The Funnel wordmark is set in text (IBM Plex Sans 600). Author: Imam Hidayat. Website: funnel.app.
