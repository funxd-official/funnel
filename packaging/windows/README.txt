Funnel for Windows
==================
Version {{VERSION}}

About Funnel
------------
Funnel is a desktop API client for gRPC, REST and WebSocket.

  - Send REST requests, gRPC calls (from .proto files or straight from a
    running server) and WebSocket messages.
  - Import .proto files, Postman collections, cURL commands and .env files.
  - Keep environments (Local, Staging, Production); secret values stay in
    Windows Credential Manager and never in your files.
  - History of every request, functional Tests and Load tests.
  - Share collections and tests with your team through Git; secrets are
    never committed.

Made by Imam Hidayat · funnel.app
License: MIT. Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License).

No installer needed: keep this folder anywhere and double-click Funnel.exe.

First launch
------------
Funnel is not code-signed yet, so Windows SmartScreen may say
"Windows protected your PC". Click "More info", then "Run anyway".
This is only needed once.

Where your data lives
---------------------
%USERPROFILE%\funnel-workspace        collections and tests (share it with Git)
%APPDATA%\Funnel                        environments, history, settings
Windows Credential Manager              secret values (tokens, passwords)

To share collections with a team, choose a folder inside a Git repository
in Settings > General > Workspace folder, or use the Git page.
