Funnel for Linux
================
Version {{VERSION}}

About Funnel
------------
Funnel is a desktop API client for gRPC, REST and WebSocket.

  - Send REST requests, gRPC calls (from .proto files or straight from a
    running server) and WebSocket messages.
  - Import .proto files, JSON collections, cURL commands and .env files.
  - Keep environments (Local, Staging, Production); secret values stay in
    your system Secret Service / Keyring and never in your files.
  - History of every request, functional Tests and Load tests.
  - Share collections and tests with your team through Git; secrets are
    never committed.

Made by Imam Hidayat · funnel.app
License: MIT. Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License).

Running Funnel
--------------
No installation needed. Open a terminal in this folder and run:

  ./funnel

Optional: Desktop integration
-----------------------------
To add Funnel to your application menu and system PATH:

  mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
  cp funnel ~/.local/bin/
  cp funnel.desktop ~/.local/share/applications/
  cp funnel.png ~/.local/share/icons/hicolor/256x256/apps/

Where your data lives
---------------------
~/.local/share/funnel/workspace   collections and tests (share it with Git)
~/.local/share/funnel             environments, history, settings
Linux Secret Service / Keyring    secret values (tokens, passwords)

To share collections with a team, choose a folder inside a Git repository
in Settings > General > Workspace folder, or use the Git page.

