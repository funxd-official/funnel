"""A sixth round of negative and edge cases: what changed after the fifth
round and had no case yet - the audit's fixes (lost edits, wrong messages)
and what the Windows run after it found (Git's file watcher, named pipes).

Most of these read the screen itself, with the `texts` and `clicktext:`
steps: a sentence that is put together where it is drawn (a toast's Undo
link, the status bar's hint, a card on About) isn't in the state dump."""

import base64
import hashlib
import json
import os
import re
import socket
import struct
import subprocess
import sys
import threading
import time
import zipfile

import e2e_ne_common as C
import e2e_ne5_app as A5
from e2e_ne_common import field, write
from e2e_ne4_requests import alive, resp, settings_file, tabs, toasts

# The look to draw, whatever the computer: the wording differs between them.
WIN = {"env": {"FUNNEL_PLATFORM": "windows"}}
MAC = {"env": {"FUNNEL_PLATFORM": "macos"}}
GIT = ["git", "-c", "user.name=e2e", "-c", "user.email=e2e@funnel.test", "-c", "commit.gpgsign=false",
       "-c", "init.defaultBranch=main"]


def rows(home, name=""):
    """What the `texts[:NAME]` step wrote: [(x, y, width, height, text)] in
    the order drawn."""
    out = []
    try:
        with open(os.path.join(home, "texts-%s.txt" % name if name else "texts.txt"), encoding="utf-8") as f:
            for line in f:
                x, y, w, h, text = line.rstrip("\n").split("\t", 4)
                out.append((float(x), float(y), float(w), float(h), text))
    except (OSError, ValueError):
        pass
    return out


def shown(home, name=""):
    """The same as one text, a row per line ("" when the step didn't run)."""
    return "\n".join(r[4] for r in rows(home, name))


def state_of(home, name):
    try:
        return C.H.read(os.path.join(home, "state-%s.txt" % name))
    except OSError:
        return ""


def tree(state):
    """The sample collection's line of the dump: every request by name."""
    return next((l for l in state.splitlines() if l.startswith("tree ")), "")


def look(opts, **more):
    return dict(opts, **more)


# ------------------------------------------------- Collections, tabs, History

def ws_watch():
    """A WebSocket server that keeps when each connection opened and ended
    (a close frame, or the socket going away). Returns (URL, events): a list
    of ("open" | "end", time)."""
    events = []
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)

    def serve(c):
        try:
            req = b""
            while b"\r\n\r\n" not in req:
                got = c.recv(4096)
                if not got:
                    return
                req += got
            key = re.search(rb"(?i)sec-websocket-key:\s*(\S+)", req).group(1)
            accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
            c.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                      b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
            events.append(("open", time.time()))
            try:
                while True:
                    head = c.recv(2)
                    if len(head) < 2 or head[0] & 0x0F == 8:
                        break
                    n = head[1] & 0x7F
                    n = struct.unpack(">H", c.recv(2))[0] if n == 126 else n
                    c.recv(4 + n)  # the mask and what it covers: small frames only
            except OSError:
                pass
            events.append(("end", time.time()))
        finally:
            c.close()

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=serve, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return "ws://127.0.0.1:%d/live" % srv.getsockname()[1], events


def collection_cases(tmp):
    base, _ = C.neg_server()
    feed, events = ws_watch()

    def undo_on(nth, opts):
        """Two requests deleted one after the other (Get user, then Create
        session), then Undo on the toast that is `nth` from the top."""
        link = "Undo Ctrl+Z" if opts is WIN else "Undo ⌘Z"
        return "sample,tab:1,delete,confirm,tab:1,delete,confirm,x,texts:toasts,clicktext:%s@%d,x,x,dump" % (link, nth)

    def brought_back(nth, name):
        """The toast that was clicked is the one about `name`, that request is
        back and the other one is still deleted."""
        other = "Create session" if name == "Get user" else "Get user"

        def check(h, s):
            drawn = rows(h, "toasts")
            links = sorted((r for r in drawn if r[4].startswith("Undo ") and "available" not in r[4]), key=lambda r: r[1])
            titles = [r for r in drawn if r[4].startswith("Deleted ")]
            if len(links) != 2 or len(titles) != 2:
                return False
            beside = min(titles, key=lambda r: abs(r[1] - links[nth - 1][1]))[4]
            return name in beside and name in tree(s) and other not in tree(s)
        return check

    def closed_at_once(h, s):
        """The socket ended when the request was deleted, seconds before the app quit."""
        ends = [t for what, t in events if what == "end"]
        return ("Echo feed" not in tabs(s) and "Echo feed" not in tree(s) and len(ends) == 1
                and time.time() - ends[0] > 4)

    cases = [
        ("CN91 Negative: Undo on the older of two toasts brings back that toast's request, not the newest (Windows look)",
         undo_on(2, WIN), brought_back(2, "Get user"), WIN),
        ("CN92 Negative: Undo on the older of two toasts brings back that toast's request, not the newest (Mac look)",
         undo_on(2, MAC), brought_back(2, "Get user"), MAC),
        ("CE91 Edge: Undo on the newest of two toasts brings back the newest, and the older stays deleted",
         undo_on(1, WIN), brought_back(1, "Create session"), WIN),
        ("CN93 Negative: deleting a request whose WebSocket is connected closes the connection then, not when Funnel quits",
         "sample,tab:4,seturl:%s,send,x,x,dump:connected,delete,confirm,x,x,x,x,x,x,dump" % feed,
         lambda h, s: "Connected" in field(state_of(h, "connected"), "ws_log") and closed_at_once(h, s)),
        ("HE91 Edge: the toast after clearing History offers Undo and doesn't say 'History is kept'",
         "sample,tab:1,seturl:%s/he91,send,x,x,history,x,clearhistory,x,texts:cleared,dump" % base,
         lambda h, s: "History cleared" in shown(h, "cleared") and "Undo " in shown(h, "cleared")
         and "History is kept" not in shown(h, "cleared"), WIN),
        ("HE92 Edge: the toast after deleting a request does say 'History is kept'",
         "sample,tab:1,delete,confirm,x,texts:deleted,dump",
         lambda h, s: "Deleted " in shown(h, "deleted") and "History is kept" in shown(h, "deleted"), WIN),
    ]
    return C.run_cases(tmp, "collections6", cases)


# ------------------------------------------------- Examples, palette, menu

def example_cases(tmp):
    base, _ = C.neg_server()
    example = "sample,tab:1,seturl:%s/x6,send,x,x,saveexample,x,x," % base
    request_commands = ("Send request", "Duplicate request", "Copy as cURL")
    copies = lambda s: tree(s).count("Get user")

    cases = [
        ("XN94 Negative: with an example's tab in front, the palette offers no request commands",
         example + "palette,x,texts:palette,key:Escape,x,dump",
         lambda h, s: field(s, "active") == 'Some("200 OK")' and "New HTTP request" in shown(h, "palette")
         and not any(c in shown(h, "palette") for c in request_commands)),
        ("XE94 Edge: with a request's tab in front, the palette starts with Send request",
         "sample,tab:1,x,palette,x,texts:palette,key:Escape,x,dump",
         lambda h, s: "Send request" in shown(h, "palette") and "New HTTP request" in shown(h, "palette")),
        ("XN95 Negative: Edit > Duplicate request does nothing for an example's tab (Windows menu)",
         example + "clicktext:Edit,x,texts:menu,clicktext:Duplicate request,x,x,dump",
         lambda h, s: "Duplicate request" in shown(h, "menu") and copies(s) == 1 and field(s, "active") == 'Some("200 OK")', WIN),
        ("XE95 Edge: Edit > Duplicate request makes the copy for a request's tab (Windows menu)",
         "sample,tab:1,x,clicktext:Edit,x,texts:menu,clicktext:Duplicate request,x,x,dump",
         lambda h, s: "Duplicate request" in shown(h, "menu") and copies(s) == 2, WIN),
        ("XN96 Negative: Edit > Rename request opens nothing for an example's tab (Windows menu)",
         example + "clicktext:Edit,x,clicktext:Rename request,x,x,dump",
         lambda h, s: field(s, "dialog") == "none" and field(s, "active") == 'Some("200 OK")', WIN),
    ]
    return C.run_cases(tmp, "examples6", cases)


# ------------------------------------------------------------------ Requests

def rest_cases(tmp):
    base, _ = C.neg_server()
    # Send (8 s), open the method list over it, Esc: the list closes, the request goes on.
    popup = ("sample,tab:1,seturl:%s/delay/8,x,send,clicktext:GET@2,x,dump:open,key:Escape,x,dump:closed,"
             "x,x,x,x,x,x,x,dump" % base)

    def went_on(h, s):
        opened, closed = state_of(h, "open"), state_of(h, "closed")
        return (field(opened, "popup_open") == "true" and "Sending" in field(opened, "status")
                and field(closed, "popup_open") == "false" and "Sending" in field(closed, "status")
                and resp(s).startswith("200") and "cancelled" not in field(s, "status"))

    cases = [
        ("RN93 Negative: Esc that closes an open list leaves the request that is being sent alone", popup, went_on, WIN),
        ("RE93 Edge: with nothing open, Esc on Collections still cancels the request",
         "sample,tab:1,seturl:%s/delay/8,x,send,x,key:Escape,x,x,dump" % base,
         lambda h, s: not resp(s).startswith("200") and "Sending" not in field(s, "status")),
        ("RN94 Negative: Esc on another page doesn't cancel the request sent from Collections",
         "sample,tab:1,seturl:%s/delay/6,x,send,x,history,x,key:Escape,x,x,x,x,x,x,collections,x,dump" % base,
         lambda h, s: resp(s).startswith("200")),
    ]
    return C.run_cases(tmp, "rest6", cases)


# -------------------------------------------------------- Settings and layout

def layout_cases(tmp):
    keyring = "macOS Keychain" if sys.platform == "darwin" else "the system keyring"

    def hints(h, name):
        """What the status bar says the main shortcut does on this page ("Ctrl+↵ send" gives ["send"])."""
        drawn = rows(h, name)
        bar = next((r[1] for r in drawn if r[4] == "? shortcuts"), None)  # the status bar's last item
        return [r[4].split("↵ ", 1)[1] for r in drawn if bar is not None and abs(r[1] - bar) < 8 and "↵ " in r[4]]

    pages = "sample,tab:1,x,texts:collections,history,x,texts:history,tests,x,texts:tests,about,x,texts:about,dump"

    cases = [
        ("LYN91 Negative: a settings file from before 'Mask secrets on screen' was removed loads, and keeps its other settings",
         settings_file({"mask_secrets": False, "response_below": True, "sidebar_width": 300}, "sample,tab:1,general,x,texts:general,dump"),
         lambda h, s: alive(s) and field(s, "response_below").startswith("true") and "saved=Some(300.0)" in field(s, "sidebar_width")
         and "Reopen tabs from last time" in shown(h, "general") and "Mask secrets" not in shown(h, "general")),
        ("LYE91 Edge: Settings has no search box, and every page is still listed",
         "general,x,texts:general,dump",
         lambda h, s: "Search settings" not in shown(h, "general")
         and all(p in shown(h, "general") for p in ("Accounts", "Appearance", "Data & privacy", "Keyboard shortcuts", "About & updates"))),
        ("ACE91 Edge: Accounts says tokens are stored in Windows Credential Manager (Windows look)",
         "accounts,x,texts:accounts,dump",
         lambda h, s: "Tokens are stored in Windows Credential Manager" in shown(h, "accounts")
         and "eychain" not in shown(h, "accounts") and "keyring" not in shown(h, "accounts"), WIN),
        ("ACE92 Edge: Accounts names this system's own store, not Windows', with the Mac look",
         "accounts,x,texts:accounts,dump",
         lambda h, s: "Tokens are stored in %s" % keyring in shown(h, "accounts")
         and "Credential Manager" not in shown(h, "accounts"), MAC),
        ("LYE92 Edge: the status bar says 'send' on Collections only, 'run test' on Tests, nothing on History and About",
         pages,
         lambda h, s: hints(h, "collections") == ["send"] and hints(h, "tests") == ["run test"]
         and hints(h, "history") == [] and hints(h, "about") == []
         and all("? shortcuts" in shown(h, page) for page in ("history", "about")), WIN),
    ]
    return C.run_cases(tmp, "layout6", cases)


# ------------------------------------------------------- Load tests, reports

def load_cases(tmp):
    base, _ = C.neg_server()
    ran = "sample,tab:1,seturl:%s/%s,x,newload:1,close,loadcmd:oha -n 300 -c 4,x,runload,loadwait,x,x,texts:result,"
    out = lambda h: os.path.join(h, "out")
    report = lambda name: {"env": {"FUNNEL_REPORT_DIR": os.path.join(tmp, "ne", "load6", name, "out")}}

    def histogram(h):
        """The histogram's row labels: the left column between its title and the next card."""
        drawn = rows(h, "result")
        title = next((r for r in drawn if r[4] == "Response time histogram"), None)
        below = next((r for r in drawn if r[4] == "Throughput"), None)
        if not title or not below:
            return []
        return [r[4] for r in drawn if title[1] < r[1] < below[1] and abs(r[0] - title[0]) < 40 and r[4].endswith(("ms", " s"))]

    def one_page(h, s):
        pdfs = [open(os.path.join(out(h), p), "rb").read() for p in os.listdir(out(h)) if p.endswith(".pdf")]
        counts = [int(n) for pdf in pdfs for n in re.findall(rb"/Count (\d+)", pdf)]
        if len(pdfs) != 1 or not counts:
            return False
        said = "1 page" if max(counts) == 1 else "%d pages" % max(counts)
        return said in toasts(s) and "1 pages" not in toasts(s)

    def with_out(steps):
        def setup(home):
            os.makedirs(out(home), exist_ok=True)
            return steps
        return setup

    cases = [
        ("LDE91 Edge: the histogram rows of a fast server each read their own number",
         ran % (base, "lde91") + "dump",
         lambda h, s: "count=300 failed=0" in field(s, "load_runs") and len(histogram(h)) >= 5
         and len(set(histogram(h))) == len(histogram(h)), WIN),
        # Every PDF report so far has two pages or more, so "1 page" itself is checked by `plural`'s unit test.
        ("RPE91 Edge: the toast of a saved PDF says as many pages as the file has, and never '1 pages'",
         with_out("sample,tab:1,seturl:%s/rpe91,x,newtest,close,addtest:1,x,runtest,testwait,x,exportreport:pdf,x,x,x,dump" % base),
         one_page, report("RPE91")),
    ]
    return C.run_cases(tmp, "load6", cases)


# -------------------------------------------------------------------- Updates

def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd6")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates6 U0 funnel-release is built", False, "", d)]
    key = os.path.join(d, "k.key")
    public = subprocess.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
    base, _ = C.H.update_server(served)
    mac = sys.platform == "darwin"
    if mac:
        plat = "macos-arm64" if os.uname().machine == "arm64" else "macos-x64"
    else:
        plat = "windows-x64" if os.name == "nt" else "linux-x64"
    with zipfile.ZipFile(os.path.join(served, "f.zip"), "w") as z:
        z.writestr("Funnel/Funnel.app/Contents/marker.txt" if mac else "Funnel/funnel" + C.H.EXE, "new")
    data = open(os.path.join(served, "f.zip"), "rb").read()
    os.makedirs(os.path.join(served, "ok"), exist_ok=True)
    manifest = os.path.join(served, "ok", "latest.json")
    with open(manifest, "w", encoding="utf-8") as f:
        json.dump({"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n",
                   "platforms": {plat: {"url": base + "/f.zip", "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}}}, f)
    subprocess.run([release, "sign", manifest, key], check=True)
    env = {"env": {"FUNNEL_UPDATE_URL": base + "/ok/", "FUNNEL_UPDATE_PUBKEY": public, "FUNNEL_UPDATE_NO_RELAUNCH": "1"}, "timeout": 90}
    st = lambda s: field(s, "update_state")
    skip = "about,checkupdate,updatewait,x,skipupdate,x,x,texts:skipped,dump:skipped,"

    cases = [
        ("UPN91 Negative: a skipped version is named on About with a way to get it, not hidden behind 'up to date'",
         skip + "dump",
         lambda h, s: "Funnel 9.9.9 was skipped" in shown(h, "skipped") and "Get 9.9.9" in shown(h, "skipped")
         and "up to date" not in shown(h, "skipped").lower() and 'skipped:Some("9.9.9")' in field(s, "update_settings"), env),
        ("UPE91 Edge: Get <version> on the skipped card offers that version again",
         skip + "clicktext:Get 9.9.9,x,updatewait,x,updatewait,x,texts:again,dump",
         lambda h, s: "skipped:None" in field(s, "update_settings") and "9.9.9" in st(s)
         and "was skipped" not in shown(h, "again"), env),
    ]
    return C.run_cases(tmp, "updates6", cases)


# ------------------------------------------------------------------------ Git

def git_cases(tmp):
    """Windows only: there a Git command that only reads the repository is
    watched and stopped when it never comes back, and Funnel's own Git
    commands leave Git's file watcher out (`core.fsmonitor`): one that
    stopped answering hung `git status` for good."""
    if not C.WINDOWS:
        return []
    A5.git_template(tmp)  # made once, before the cases that copy it run side by side
    root = os.path.join(tmp, "ne", "git6-src")
    os.makedirs(root, exist_ok=True)
    on = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "core.fsmonitor", "GIT_CONFIG_VALUE_0": "true"}
    daemon = lambda h, what: subprocess.run(["git", "-C", os.path.join(h, "workspace"), "fsmonitor--daemon", what],
                                            capture_output=True, text=True, env=dict(os.environ, **on))

    def connected(home):
        remote = os.path.join(root, os.path.basename(home) + ".git")
        subprocess.run(GIT + ["init", "-q", "--bare", remote], check=True, capture_output=True)
        return ("sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,gitwho,gitwait,x,gitmsg:one,gitcommit,gitwait,x,"
                "tab:1,seturl:http://x.test/gtn91,x,x,git,gitrefresh,gitwait,x,dump" % remote)

    def no_watcher(h, s):
        watching = daemon(h, "status").returncode == 0
        daemon(h, "stop")  # whatever the answer, none is left running after the case
        return ("git_repo=true" in s and "M GET Get user" in field(s, "git_changes") and not watching)

    def stuck_inside(w, _remote):
        """A repository inside the workspace whose own `git status` never
        comes back (a filter that never ends). By the time the workspace's
        status looks in there it holds `index.lock`, as it does while it
        looks for new files in a big folder."""
        inner = os.path.join(w, "inner")
        A5.cli(w, "init", "-q", inner)
        A5.commit_file(inner, "a.txt", "a", "inner")
        A5.cli(w, "add", "inner")
        A5.cli(w, "commit", "-q", "-m", "inner")
        A5.cli(inner, "config", "filter.stuck.clean", "sleep 389")
        write(os.path.join(inner, ".git", "info", "attributes"), "a.txt filter=stuck\n")
        write(os.path.join(inner, "a.txt"), "b")
        if "inner" not in A5.cli(w, "ls-files", "--stage").stdout or "a.txt" not in A5.cli(inner, "ls-files").stdout:
            raise RuntimeError("the repository inside the workspace wasn't made")

    locked = lambda h: os.path.exists(os.path.join(A5.ws(h), ".git", "index.lock"))
    stopped = lambda h, s: [t for t in (state_of(h, "a"), state_of(h, "b"), s)
                            if "stopped responding for 60 seconds" in field(t, "status")
                            and "Nothing was changed" in field(t, "status")]

    cases = [
        ("GTN92 Negative: a Git status that never comes back is stopped after a minute, says so, and leaves no lock in the repository",
         A5.seeded(tmp, "x,git," + "x," * 62 + "dump:a,x,x,x,dump:b,x,x,x,dump", stuck_inside),
         lambda h, s: alive(s) and stopped(h, s) and not locked(h), {"timeout": 170}),
        ("GTE92 Edge: closing Funnel while Git is still looking at the folder leaves no lock in the repository",
         A5.seeded(tmp, "x,git,x,x,x,dump", stuck_inside),
         # Still looking when it closed: the Git page had nothing to show yet.
         lambda h, s: alive(s) and "git_repo=true" not in s and not locked(h)),
    ]
    version = subprocess.run(["git", "--version"], capture_output=True, text=True).stdout
    if tuple(int(n) for n in re.findall(r"\d+", version)[:2]) >= (2, 36):
        cases.append(
            ("GTN91 Negative: with Git's file watcher on in the user's settings, the Git page loads and no watcher is left running",
             connected, no_watcher, {"env": on}))
    return C.run_cases(tmp, "git6", cases)


GROUPS = [
    ("ne6_collections", ("collections", "tabs", "history", "ws", "ne6", "negative", "edge"), collection_cases),
    ("ne6_examples", ("examples", "palette", "ne6", "negative", "edge"), example_cases),
    ("ne6_rest", ("rest", "ne6", "negative", "edge"), rest_cases),
    ("ne6_layout", ("layout", "accounts", "ne6", "negative", "edge"), layout_cases),
    ("ne6_load", ("load", "reports", "ne6", "negative", "edge"), load_cases),
    ("ne6_updates", ("updates", "ne6", "negative", "edge"), update_cases),
    ("ne6_git", ("git", "ne6", "negative", "edge"), git_cases),
]
