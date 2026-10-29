Funnel for macOS
================
Version {{VERSION}}

About Funnel
------------
Funnel is a desktop API client for gRPC, REST and WebSocket.

  - Send REST requests, gRPC calls (from .proto files or straight from a
    running server) and WebSocket messages.
  - Import .proto files, Postman collections, cURL commands and .env files.
  - Keep environments (Local, Staging, Production); secret values stay in
    the macOS Keychain and never in your files.
  - History of every request, functional Tests and Load tests.
  - Share collections and tests with your team through Git; secrets are
    never committed.

Made by Imam Hidayat · funnel.app
License: MIT. Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License).

First launch
------------
Funnel isn't notarized by Apple yet, so macOS blocks it the first time.

  1. Move Funnel.app to your Applications folder.
  2. Open it once. When macOS says it can't be opened, click Done.
  3. Open System Settings > Privacy & Security, scroll down to
     "Funnel was blocked..." and click Open Anyway.
     (On macOS 14 and earlier: right-click Funnel.app > Open > Open.)

This is only needed once. If macOS says Funnel "is damaged and can't be
opened", run this in Terminal, then open it again:

  xattr -dr com.apple.quarantine /Applications/Funnel.app

Needs macOS 11 or later, Apple Silicon or Intel.

Where your data lives
---------------------
~/Library/Application Support/app.Funnel.Funnel   environments, history, settings
.../app.Funnel.Funnel/workspace                    collections and tests (share it with Git)
macOS Keychain                                     secret values (tokens, passwords)

To share collections with a team, choose a folder inside a Git repository
in Settings > General > Workspace folder, or use the Git page.
