"""A fifth round of negative and edge cases (app): the Git panel, Git
accounts, app updates, the layout and the settings file, the command
palette. See e2e_ne4_more.py for the shape of a group."""

import glob
import hashlib
import http.server
import json
import os
import random
import re
import shutil
import ssl
import subprocess
import sys
import threading
import time
import zipfile

import e2e_ne_common as C
from e2e_ne_common import field, write
from e2e_ne4_requests import alive, collection_yaml, files, request_yaml, seed, settings_file, tabs, toasts
from e2e_ne4_data import names


def read(path, mode="r"):
    try:
        with open(path, mode, **({} if "b" in mode else {"encoding": "utf-8", "newline": ""})) as f:
            return f.read()
    except OSError:
        return b"" if "b" in mode else ""


def host(routes):
    """A local Git host. `routes(path, request)` gives (code, body[, headers])
    for a path without its query; None is a 404. Returns (base URL, Recorder)."""
    rec = C.Recorder()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            n = int(self.headers.get("Content-Length") or 0)
            sent = self.rfile.read(n) if n else b""
            rec.add((self.command, self.path, [(k.lower(), v) for k, v in self.headers.items()], sent))
            got = routes(self.path.split("?")[0], self) or (404, {"message": "404 Not Found"})
            code, body = got[0], got[1]
            if not isinstance(body, bytes):
                body = json.dumps(body).encode()
            self.send_response(code)
            self.send_header("Content-Type", "text/html" if body.startswith(b"<") else "application/json")
            self.send_header("Content-Length", str(len(body)))
            for k, v in (got[2] if len(got) > 2 else ()):
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        do_POST = do_GET

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return "http://127.0.0.1:%d" % server.server_address[1], rec


USER = {"username": "imam.h", "name": "Imam Hidayat"}


def reply(what, req):
    what = what(req) if callable(what) else what
    return what if isinstance(what, tuple) else (200, what)


def gitlab(user=USER, projects=None, pre=""):
    """Routes of a GitLab under `pre`: who the token is, its projects (each
    one "has Funnel files"). `user` and `projects` may be functions of the request."""
    def routes(path, req):
        if path == pre + "/api/v4/user":
            return reply(user, req)
        if path == pre + "/api/v4/projects":
            return reply(projects or [], req)
        if path.startswith(pre + "/api/v4/projects/"):
            return 200, {"file_name": "environments.yaml"}
        return (200, []) if path.startswith(pre + "/api/") else None
    return routes


def project(path, url, branch="main"):
    return {"path_with_namespace": path, "http_url_to_repo": url, "default_branch": branch,
            "last_activity_at": "2026-10-28T08:00:00Z"}


SIGN = "signin:%s:%s,x,x,signintoken:%s,signinstart,x,x,x,x,"
OPEN = "signindone,git,x,gitconnect,x,gitclonefrom:gitlab,x,x,x,x,"


# ---------------------------------------------------------------------- Git

CLI = ["git", "-c", "user.name=e2e", "-c", "user.email=e2e@funnel.test", "-c", "commit.gpgsign=false",
       "-c", "init.defaultBranch=main"]


def cli(cwd, *args, text=None):
    """Git in `cwd`, as e2e (never the user's own settings). `text` goes to its standard input."""
    return subprocess.run(CLI + ["-C", cwd] + list(args), capture_output=True, input=text, encoding="utf-8", errors="replace")


def only_in_git(w, name, text):
    """Put a file in the index that isn't on disk. NTFS has no file name with
    a line break in it, yet a commit fetched from a Mac can. Git for Windows
    refuses such a name unless told not to look (core.protectNTFS), and a
    case that went on without it would check nothing: it stops here."""
    blob = subprocess.run(CLI + ["-C", w, "hash-object", "-w", "--stdin"], capture_output=True, input=text.encode(), check=True)
    subprocess.run(CLI + ["-c", "core.protectNTFS=false", "-C", w, "update-index", "--add", "--cacheinfo",
                          "100644,%s,%s" % (blob.stdout.decode().strip(), name)], capture_output=True, check=True)


TEMPLATES = {}


def git_template(tmp):
    """A workspace with the sample collection in a repository: one commit
    ("one") on main, origin a bare folder. Made once, copied by `seeded`."""
    if tmp not in TEMPLATES:
        root = os.path.join(tmp, "ne", "git5-src")
        os.makedirs(root, exist_ok=True)
        cli(root, "init", "-q", "--bare", os.path.join(root, "tpl.git"))
        home = os.path.join(root, "tpl")
        C.H.run_app(home, "sample,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,gitwho,gitwait,x,"
                          "gitmsg:one,gitcommit,gitwait,x,x" % os.path.join(root, "tpl.git"))
        TEMPLATES[tmp] = (root, os.path.join(home, "workspace"))
    return TEMPLATES[tmp]


def ws(home):
    return os.path.join(home, "workspace")


def seeded(tmp, steps, prep=None):
    """A case whose workspace is a copy of the template, with its own remote,
    put in the state `prep(workspace, remote)` leaves it in."""
    def setup(home):
        root, template = git_template(tmp)
        shutil.copytree(template, ws(home), symlinks=True)
        remote = os.path.join(root, os.path.basename(home) + ".git")
        cli(root, "init", "-q", "--bare", remote)
        cli(ws(home), "remote", "set-url", "origin", remote)
        if prep:
            prep(ws(home), remote)
        return steps(home) if callable(steps) else steps
    return setup


def commit_file(w, name, text, message):
    write(os.path.join(w, name), text, "wb" if isinstance(text, bytes) else "w")
    cli(w, "add", "-A")
    cli(w, "commit", "-q", "-m", message)


def conflict(w, _remote=None):
    """Leave a merge open: notes.md changed on both sides."""
    commit_file(w, "notes.md", "base\n", "base notes")
    cli(w, "checkout", "-q", "-b", "side")
    commit_file(w, "notes.md", "theirs\n", "theirs")
    cli(w, "checkout", "-q", "main")
    commit_file(w, "notes.md", "ours\n", "ours")
    cli(w, "merge", "side")


def git_cases(tmp):
    root, template = git_template(tmp)
    # With the run's own setting (e2e.py `own_git_settings`), which a count of 1 would drop.
    master = {"GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": "init.defaultBranch", "GIT_CONFIG_VALUE_0": "master",
              "GIT_CONFIG_KEY_1": "core.fsmonitor", "GIT_CONFIG_VALUE_1": "false"}
    main = dict(master, GIT_CONFIG_VALUE_0="main")
    case = lambda steps, prep=None: seeded(tmp, steps, prep)
    git = lambda h, *a: cli(ws(h), *a).stdout
    log = lambda h, *a: [l for l in git(h, "log", "--format=%s", *a).split("\n") if l]
    branches = lambda h: [b for b in git(h, "branch", "--format=%(refname:short)").split("\n") if b]
    head = lambda h: git(h, "symbolic-ref", "-q", "HEAD").strip()
    merging = lambda h: os.path.exists(os.path.join(ws(h), ".git", "MERGE_HEAD"))
    at = lambda h, name, mode="r": read(os.path.join(ws(h), name), mode)
    changes = lambda s: field(s, "git_changes")
    saved = lambda h: C.read_all(files(h))
    start = "x,git,gitwait,x,"
    edit = "x,tab:1,seturl:http://x.test/%s,x,x,git,gitrefresh,gitwait,"
    finish = "gitfinish,gitwait,x,gitwait,x,dump"
    blob = lambda n: bytes([0, 255, 254, n]) * 64

    def no_remote_yet(env):
        def setup(home):
            remote = os.path.join(root, os.path.basename(home) + "-late.git")
            C.H.run_app(home, "git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,dump" % remote, env=env)
            cli(root, "init", "-q", "--bare", remote)
            cli(template, "push", "-q", remote, "main")
            # The failed try leaves no half-made repository, so the way back is Connect, not Pull.
            return "x,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,dump" % remote
        return setup

    def evil_host(home):
        # `x` takes the place of the repository name Git adds, so nothing else is made.
        url = '--upload-pack=sh -c "touch %s" x' % os.path.join(home, "pwned73")
        base, _ = host(gitlab(projects=[project("team/shop", url)]))
        return SIGN % ("gitlab", base, "glpat-any") + OPEN + "branchwait,x,dump"

    def odd_names(w, _):
        if C.WINDOWS:
            return odd_names_windows(w)
        for name in ("a\nb.txt", "m.txt", "z.txt"):
            write(os.path.join(w, name), name[0].upper() + "1\n")
        cli(w, "add", "-A")
        cli(w, "commit", "-q", "-m", "two")
        for name in ("m.txt", "z.txt"):
            write(os.path.join(w, name), name[0].upper() + "2\n")
        cli(w, "commit", "-q", "-am", "three")

    def odd_names_windows(w):
        """The same two commits; the name with the line break only in Git."""
        only_in_git(w, "a\nb.txt", "A1\n")
        for n, message in (("1", "two"), ("2", "three")):
            for name in ("m.txt", "z.txt"):
                write(os.path.join(w, name), name[0].upper() + n + "\n")
            cli(w, "add", "m.txt", "z.txt")
            cli(w, "commit", "-q", "-m", message)
        if "a\nb.txt" not in cli(w, "ls-tree", "-r", "-z", "--name-only", "HEAD~1").stdout:
            raise RuntimeError("the commit has no file with a line break in its name")

    def own_text(h, s):
        """GTN77: every file has its own text. Windows can't write the name
        with the line break, so there the restore says so and stops: the others
        hold their own text, old or new, and nothing else got the odd file's."""
        lf = lambda name: at(h, name).replace("\r\n", "\n")
        if not C.WINDOWS:
            return (at(h, "m.txt"), at(h, "z.txt"), at(h, "a\nb.txt")) == ("M1\n", "Z1\n", "A1\n")
        stray = [p for p in glob.glob(os.path.join(ws(h), "*")) if os.path.isfile(p) and "A1" in read(p)]
        return (alive(s) and lf("m.txt") in ("M1\n", "M2\n") and lf("z.txt") in ("Z1\n", "Z2\n") and stray == []
                and "Can't write" in toasts(s))

    def line_break_name(w, _):
        if C.WINDOWS:  # as a pull from a Mac leaves it: known to Git, not on disk
            only_in_git(w, "a\nb.txt", "x\n")
            cli(w, "commit", "-q", "-m", "a name with a line break")
            if "a\nb.txt" not in cli(w, "status", "--porcelain=v1", "-z").stdout:
                raise RuntimeError("Git doesn't list the file with a line break in its name")
        else:
            write(os.path.join(w, "a\nb.txt"), "x\n")

    def hook(w, _):
        path = write(os.path.join(w, ".git", "hooks", "pre-commit"), "#!/bin/sh\necho 'hook says no 76' >&2\nexit 1\n")
        os.chmod(path, 0o755)

    def gone_upstream(w, remote):
        cli(w, "push", "-q", "-u", "origin", "main")
        cli(remote, "update-ref", "-d", "refs/heads/main")

    def nested(w, _):
        inner = os.path.join(w, "inner")
        cli(w, "init", "-q", inner)
        commit_file(inner, "keep.txt", "keep\n", "inner")

    def broken_link(w, _):
        C.rmtree(os.path.join(w, ".git"))
        write(os.path.join(w, ".git"), "gitdir: %s\n" % os.path.join(os.path.dirname(w), "gone-gitdir"))

    def binary_conflict(w, _):
        commit_file(w, "logo.bin", blob(1), "logo")
        cli(w, "checkout", "-q", "-b", "side")
        commit_file(w, "logo.bin", blob(2), "theirs")
        cli(w, "checkout", "-q", "main")
        commit_file(w, "logo.bin", blob(3), "ours")
        cli(w, "merge", "side")

    def deleted_here(w, _):
        commit_file(w, "notes.md", "base\n", "base notes")
        cli(w, "checkout", "-q", "-b", "side")
        commit_file(w, "notes.md", "theirs\n", "theirs")
        cli(w, "checkout", "-q", "main")
        cli(w, "rm", "-q", "notes.md")
        cli(w, "commit", "-q", "-m", "ours: no notes")
        cli(w, "merge", "side")

    def settled(w, _):
        cli(w, "checkout", "-q", "-b", "side")
        commit_file(w, "side.txt", "side\n", "theirs")
        cli(w, "checkout", "-q", "main")
        commit_file(w, "main.txt", "main\n", "ours")
        cli(w, "merge", "--no-commit", "--no-ff", "side")

    def long_names(w, _):
        cli(w, "checkout", "-q", "-b", "feature/" + "a-very-long-name-" * 5)
        cli(w, "remote", "set-url", "origin", "https://git.example.test/team/" + "a-very-long-name-" * 5 + ".git")

    def many(w, _):
        for i in range(150):
            cli(w, "commit", "-q", "--allow-empty", "-m", "c%d" % i)

    def ahead_and_behind(w, remote):
        cli(w, "push", "-q", "-u", "origin", "main")
        other = w + "-teammate"
        cli(os.path.dirname(w), "clone", "-q", remote, other)
        commit_file(other, "theirs.txt", "t\n", "theirs")
        cli(other, "push", "-q", "origin", "main")
        commit_file(w, "mine1.txt", "1\n", "mine 1")
        commit_file(w, "mine2.txt", "2\n", "mine 2")

    def globs(w, _):
        write(os.path.join(w, "a[b].txt"), "1\n")
        commit_file(w, "ab.txt", "1\n", "two files")
        for name in ("a[b].txt", "ab.txt"):
            write(os.path.join(w, name), "2\n")

    # A quote can't be in a file name on Windows: the other odd characters stay.
    odd = "my 'notes' #1 日本.md" if C.WINDOWS else 'my "notes" #1 日本.md'
    cases = [
        ("GTN71 Negative: switching to a branch named -f never throws an uncommitted edit away",
         case(edit % "kept71" + "gitswitch:-f,x,gitswitchok,gitwait,x,gitwait,x,dump", lambda w, _: cli(w, "update-ref", "refs/heads/-f", "HEAD")),
         lambda h, s: alive(s) and ("kept71" in saved(h) or "kept71" in git(h, "stash", "show", "-p")
                                    or field(s, "dialog").startswith("git-switch"))),
        ("GTN72 Negative: an address typed in Open from Git that starts with --upload-pack runs nothing",
         'git,x,gitconnect,x,gitclonetab,gitcloneurl:--upload-pack=cd "$FUNNEL_HOME"&&touch pwned72;:a/b,x,x,branchwait,x,dump',
         lambda h, s: alive(s) and not os.path.exists(os.path.join(h, "pwned72"))),
        ("GTN73 Negative: a clone address sent by the Git server that starts with --upload-pack runs nothing", evil_host,
         lambda h, s: alive(s) and not os.path.exists(os.path.join(h, "pwned73"))),
        ("GTN74 Negative: a commit stopped by a locked index says so and keeps the message",
         case(edit % "n74" + "gitmsg:keep this message 74,gitcommit,gitwait,x,dump", lambda w, _: write(os.path.join(w, ".git", "index.lock"), "")),
         lambda h, s: log(h) == ["one"] and "keep this message 74" in field(s, "git_message") and "didn't finish" in toasts(s)),
        ("GTN75 Negative: Push with no branch checked out says you're not on a branch",
         case(start + "gitidle,gitpush,gitwait,x,dump", lambda w, _: cli(w, "checkout", "-q", "--detach")),
         lambda h, s: "not on a branch" in toasts(s) and log(h) == ["one"]),
        ("GTN76 Negative: a commit refused by a pre-commit hook shows the hook's words and keeps the message",
         case(edit % "n76" + "gitmsg:blocked by hook 76,gitcommit,gitwait,x,dump", hook),
         lambda h, s: log(h) == ["one"] and "hook says no 76" in toasts(s) and "blocked by hook 76" in field(s, "git_message")),
        ("GTN77 Negative: Restore of a commit with a line break in a file name puts no file's text into another",
         case(start + "gitcommits,x,gitselcommit:1,x,gitrestore,gitwait,x,dump", odd_names),
         own_text),
        ("GTN78 Negative: a new branch Git refuses (a/.b) with 'leave my changes here' puts the changes back",
         case(edit % "kept78" + "gitnewbranch,x,gitbranchset:a/.b+leave,gitbranchok,gitwait,x,gitwait,x,dump"),
         lambda h, s: "kept78" in saved(h) and git(h, "stash", "list") == "" and head(h) == "refs/heads/main"
         and "didn't finish" in toasts(s)),
        ("GTN79 Negative: a branch main/sub while main exists is refused and says why",
         case(start + "gitbranch:main/sub,gitwait,x,dump"), lambda h, s: branches(h) == ["main"] and "didn't finish" in toasts(s)),
        ("GTN80 Negative: Pull after the branch was deleted on the remote says there's nothing to pull, the commit stays",
         case(start + "gitidle,gitpull,gitwait,x,dump", gone_upstream), lambda h, s: "nothing to pull" in toasts(s) and log(h) == ["one"]),
        ("GTN81 Negative: after a first Connect that failed, a second Connect brings the team's collections (Git that starts on master)",
         no_remote_yet(master), lambda h, s: "tree Shop Backend" in s, {"env": master}),
        ("GTN82 Negative: a token in the remote's address isn't copied into settings.json by Disconnect",
         "sample,git,x,gitconnect,giturl:http://oauth2:glpat-remote82@127.0.0.1:9/shop.git,x,gitconfirm,gitwait,x,"
         "disconnect,x,disconnectok,gitwait,x,x,dump",
         lambda h, s: "git_disconnected" in read(os.path.join(h, "settings.json"))
         and "glpat-remote82" not in read(os.path.join(h, "settings.json"))),
        ("GTN83 Negative: Discard of a repository inside the workspace deletes nothing in it and says why",
         case(start + "gitsel:0,x,gitdiscard,gitwait,x,dump", nested),
         lambda h, s: at(h, "inner/keep.txt") == "keep\n" and os.path.isdir(os.path.join(ws(h), "inner", ".git")) and toasts(s) != "[]"),
        ("GTN84 Negative: Restore this version during a merge doesn't write over the file in conflict",
         case(start + "gitcommits,x,gitselcommit:1,x,gitrestore,gitwait,x,dump", conflict),
         lambda h, s: "<<<<<<<" in at(h, "notes.md") and merging(h)),
        ("GTN85 Negative: a damaged Git index says so and the collections still open",
         case(start + "tab:1,x,dump", lambda w, _: write(os.path.join(w, ".git", "index"), b"not an index", "wb")),
         lambda h, s: "Get user" in tabs(s) and ("Git:" in field(s, "status") or toasts(s) != "[]")),
        ("GTN86 Negative: a .git file that points at a folder that is gone doesn't stop the app or touch the collections",
         case(lambda home: "x,git,x,gitconnect,giturl:%s,x,gitconfirm,gitwait,x,tab:1,x,dump" % os.path.join(root, "GTN86.git"), broken_link),
         lambda h, s: "Get user" in tabs(s) and "Get user" in saved(h) and toasts(s) != "[]"),
        # ---- edge
        ("GTE71 Edge: with no branch checked out, a commit is still made there",
         case(edit % "e71" + "gitmsg:on a detached head,gitcommit,gitwait,x,dump", lambda w, _: cli(w, "checkout", "-q", "--detach")),
         lambda h, s: log(h) == ["on a detached head", "one"] and head(h) == ""),
        ("GTE72 Edge: spaces in the New branch dialog become dashes",
         case(start + "gitnewbranch,x,gitbranchset:my new branch,gitbranchok,gitwait,x,gitwait,x,dump"),
         lambda h, s: head(h) == "refs/heads/my-new-branch"),
        ("GTE73 Edge: a branch and a tag with one name: the branch is the one switched to",
         case(start + "gitswitch:v1,gitwait,x,gitwait,x,dump", lambda w, _: (cli(w, "branch", "v1"), cli(w, "tag", "v1"))),
         lambda h, s: head(h) == "refs/heads/v1" and 'branch=Some("v1")' in s),
        ("GTE74 Edge: a branch named like a folder of the workspace (collections) is switched to",
         case(start + "gitswitch:collections,gitwait,x,gitwait,x,dump", lambda w, _: cli(w, "branch", "collections")),
         lambda h, s: head(h) == "refs/heads/collections" and "Get user" in saved(h)),
        ("GTE75 Edge: a conflict in a file that isn't text is settled as theirs, byte for byte",
         case(start + "gitchoose:0:0:theirs,x," + finish, binary_conflict),
         lambda h, s: at(h, "logo.bin", "rb") == blob(2) and not merging(h)),
        ("GTE76 Edge: you deleted a file they changed: keeping yours finishes the merge without it",
         case(start + "gitchoose:0:0:ours,x," + finish, deleted_here),
         lambda h, s: not os.path.exists(os.path.join(ws(h), "notes.md")) and not merging(h) and git(h, "ls-files", "notes.md") == ""),
        ("GTE77 Edge: a merge left open with nothing to settle is finished from the app",
         case(start + finish, settled),
         lambda h, s: not merging(h) and len(log(h, "--merges")) == 1
         and at(h, "side.txt").replace("\r\n", "\n") == "side\n"),  # Git for Windows checks text out with CRLF
        ("GTE78 Edge: of 151 commits the newest 100 are listed, newest first", case(start + "gitcommits,x,dump", many),
         lambda h, s: field(s, "git_commits").startswith('[("c149"') and field(s, "git_commits").count('("c') == 100),
        ("GTE79 Edge: on a branch with no commit yet (orphan), everything is new and the first commit is made",
         case(start + "gitmsg:first on fresh,gitcommit,gitwait,x,dump", lambda w, _: cli(w, "checkout", "-q", "--orphan", "fresh")),
         lambda h, s: log(h) == ["first on fresh"] and head(h) == "refs/heads/fresh"),
        ("GTE80 Edge: a %s file with a line break in its name doesn't make an edited request look like a new collection"
         % ("missing" if C.WINDOWS else "new"),
         case(edit % "e80" + "x,dump", line_break_name),
         lambda h, s: "M GET Get user" in changes(s) and "New collection" not in changes(s)),
        ("GTE81 Edge: with a repository inside the workspace, a change to a request is still committed",
         case(edit % "e81" + "gitmsg:with a nested repository,gitcommit,gitwait,x,dump", nested),
         lambda h, s: log(h)[0] == "with a nested repository" and at(h, "inner/keep.txt") == "keep\n"),
        ("GTE82 Edge: a file with quotes, spaces, # and CJK in its name is listed under that name",
         case(start + "dump", lambda w, _: write(os.path.join(w, odd), "hi\n")),
         lambda h, s: odd.replace('"', '\\"') in changes(s)),
        ("GTE83 Edge: two commits to push and one to pull are counted",
         case(start + "gitidle,gitfetch,gitwait,x,gitwait,x,dump", ahead_and_behind), lambda h, s: "ahead=2 behind=1" in s),
        ("GTE84 Edge: a new file named -rf.md is listed, shows its diff and is the only thing Discard removes",
         case(start + "gitsel:0,gitraw,x,dump:raw,gitdiscard,gitwait,x,dump", lambda w, _: write(os.path.join(w, "-rf.md"), "x\n")),
         lambda h, s: int(field(read(os.path.join(h, "state-raw.txt")), "git_raw") or 0) > 0
         and "-rf.md" in changes(read(os.path.join(h, "state-raw.txt")))
         and not os.path.exists(os.path.join(ws(h), "-rf.md")) and "Get user" in saved(h) and changes(s) == "[]"),
        ("GTE85 Edge: Discard of a[b].txt leaves the change in ab.txt alone", case(start + "gitsel:0,x,gitdiscard,gitwait,x,dump", globs),
         lambda h, s: (at(h, "a[b].txt"), at(h, "ab.txt")) == ("1\n", "2\n")),
        ("GTE86 Edge: a commit subject with a control character (U+001F) in it is listed whole",
         case(start + "gitcommits,x,dump", lambda w, _: cli(w, "commit", "-q", "--allow-empty", "-m", "left\x1fright")),
         lambda h, s: "left\\u{1f}right" in field(s, "git_commits")),
        ("GTE88 Edge: a very long branch name doesn't push the Commits sidebar wider",
         case(start + "gitcommits,gitwait,x,x,dump", long_names),
         lambda h, s: field(s, "sidebar_width").startswith("Some(264.0)")),
        ("GTE89 Edge: after Disconnect, the link to a very long repository name doesn't push the sidebar wider",
         case(start + "disconnect,x,disconnectok,gitwait,x,x,dump", long_names),
         lambda h, s: field(s, "sidebar_width").startswith("Some(264.0)")),
        ("GTE87 Edge: after a first Connect that failed, a second Connect brings the team's collections (Git that starts on main)",
         no_remote_yet(main), lambda h, s: "tree Shop Backend" in s, {"env": main}),
        ("GTE90 Edge: Push when the remote has every commit says so, and doesn't say a commit was pushed",
         case(start + "gitpush,gitwait,x,gitwait,x,gitpush,gitwait,x,dump"),
         lambda h, s: "Nothing to push" in toasts(s) and toasts(s).count("Pushed ") == 1),
        ("GTN90 Negative: a tab with edits closed during a merge stays open, and says why",
         case("x,tab:1,seturl:http://x.test/gtn90,x,x,closeall,x,x,dump", conflict),
         lambda h, s: "Get user" in tabs(s) and "stays open" in toasts(s)),
    ]
    return C.run_cases(tmp, "git5", cases)


# ----------------------------------------------------------------- Accounts

def account(user, status="SignedOut", server="https://git.company.id", **more):
    return dict({"provider": "GitLab", "server": server, "user": user, "name": user.title(), "method": "Token",
                 "status": status}, **more)


def account_cases(tmp):
    ebase = C.H.edge_server()
    accounts = lambda s: field(s, "accounts")
    connected = lambda s: accounts(s).count("Connected")
    on_disk = lambda h: read(os.path.join(h, "accounts.json"))
    lab = lambda **kw: host(gitlab(**kw))[0]
    sign = lambda base, token="glpat-any", provider="gitlab": SIGN % (provider, base, token)
    at = lambda req, path: "http://%s/%s.git" % (req.headers.get("Host"), path)
    bearer = lambda req: req.headers.get("Authorization", "")
    cut = '[{"provider": "GitLab", "server": "https://git.company.id", "user": "imam"'
    names_seen = []

    def with_file(text, steps):
        def setup(home):
            write(os.path.join(home, "accounts.json"), text if isinstance(text, str) else json.dumps(text))
            return steps
        return setup

    def bitbucket(who=None, header=None, display=None):
        def routes(path, req):
            if path == "/rest/api/1.0/application-properties":
                return 200, {"version": "8.19.0", "displayName": "Bitbucket"}, ((("X-AUSERNAME", header),) if header else ())
            if path == "/plugins/servlet/applinks/whoami" and who is not None:
                return 200, who
            if path.startswith("/rest/api/1.0/users/") and display:
                return 200, {"slug": path.rsplit("/", 1)[-1], "displayName": display}
            return None
        return host(routes)[0]

    def pages(req):
        page = int((re.search(r"[?&]page=(\d+)", req.path) or [0, 1])[1])
        return [project("team/p%d" % i, at(req, "team/p%d" % i)) for i in range((page - 1) * 100, min(page * 100, 250))]

    def renamed(req):
        names_seen.append(1)
        return {"username": "same81", "name": "Old Name" if len(names_seen) == 1 else "New Name"}

    def endless(home):
        base, rec = host(gitlab(projects=lambda req: [project("team/q%d" % i, at(req, "team/q%d" % i)) for i in range(100)]))
        endless.rec = rec
        return sign(base) + OPEN + "x,x,x,dump"

    slow_user = lambda req: (time.sleep(2.5), {"username": "late72", "name": "Late"})[1]
    slow_projects = lambda req: (time.sleep(3), [project("team/slow", at(req, "team/slow"))])[1]
    local = lab(user={"username": "one80", "name": "One"}).replace("127.0.0.1", "%s")
    cases = [
        ("ACN71 Negative: a password typed inside the server address isn't kept in the accounts file or the list",
         sign("http://oauth2:glpat-url71@" + lab(user={"username": "url71", "name": "U"})[len("http://"):]) + "accounts,x,dump",
         lambda h, s: alive(s) and "glpat-url71" not in on_disk(h) and "glpat-url71" not in accounts(s)),
        ("ACN72 Negative: closing the sign-in window while the token is checked leaves no account the list doesn't show",
         "signin:gitlab:%s,x,x,signintoken:glpat-any,signinstart,close,x,x,x,x,x,accounts,x,dump" % lab(user=slow_user),
         lambda h, s: alive(s) and ("late72" in on_disk(h)) == ("late72" in accounts(s))),
        ("ACN73 Negative: a Bitbucket server whose who-am-I answer is a sign-in page adds no account",
         sign(bitbucket(who=b"<html><body><form>Sign in to continue</form></body></html>"), "bb-any", "bitbucket") + "accounts,x,dump",
         lambda h, s: alive(s) and connected(s) == 0),
        ("ACN74 Negative: repositories answered as an object, not a list, list nothing and don't crash",
         sign(lab(projects=lambda req: {"message": "403 Forbidden"})) + OPEN + "dump",
         lambda h, s: "repos=[]" in field(s, "dialog") and connected(s) == 1),
        ("ACN75 Negative: a repository the server gave no clone address for isn't opened",
         lambda home: sign(lab(projects=[{"path_with_namespace": "team/nourl", "default_branch": "main"}])) + OPEN
         + "gitclonefolder:%s,x,gitclone,gitwait,x,dump" % os.path.join(home, "cl"),
         lambda h, s: os.path.join(h, "cl") not in field(s, "workspace") and not os.path.exists(os.path.join(h, "cl", ".git"))
         and toasts(s) != "[]"),
        ("ACN76 Negative: a server whose repository list never ends is asked for ten pages, not for ever", endless,
         # The list is read when Connect opens and again for Open from Git: ten pages each.
         lambda h, s: alive(s) and len(endless.rec.hits("/api/v4/projects?")) in (10, 20), {"timeout": 150}),
        ("ACN77 Negative: a half-written accounts file is kept aside as it was and the app opens with no account",
         with_file(cut, "accounts,x,dump"),
         lambda h, s: accounts(s) == "[]" and [read(p) for p in glob.glob(os.path.join(h, "accounts.json.*.bad"))] == [cut]),
        ("ACN78 Negative: an account of a provider this version doesn't know doesn't take the other accounts away",
         with_file([account("keep78"), dict(account("tea78"), provider="Gitea")], "accounts,x,dump"),
         lambda h, s: "keep78" in accounts(s)),
        ("ACN79 Negative: removing the account while its repositories are still loading doesn't crash",
         sign(lab(projects=slow_projects)) + "signindone,git,x,gitconnect,x,gitclonefrom:gitlab,removeacct:0,x,acctok,x,x,x,x,dump",
         lambda h, s: alive(s) and accounts(s) == "[]"),
        ("ACN80 Negative: a token the server stops taking while repositories are listed marks the account Expired",
         sign(lab(projects=(401, {"message": "401 Unauthorized"}))) + OPEN + "accounts,x,dump",
         lambda h, s: "Expired" in accounts(s) and connected(s) == 0),
        ("ACN81 Negative: a server typed without http:// is tried over https, fails with a reason and adds no account",
         sign(ebase[len("http://"):], "glpat-good") + "dump", lambda h, s: connected(s) == 0 and "stage=failed" in field(s, "dialog")),
        # ---- edge
        ("ACE71 Edge: a GitHub Enterprise server signs in with a token",
         sign(host(lambda path, req: (200, {"login": "octo71", "name": "Octo Cat"} if path == "/api/v3/user" else []))[0], "ghp-any", "github")
         + "dump", lambda h, s: connected(s) == 1 and "github:127.0.0.1" in accounts(s) and "octo71" in accounts(s)),
        ("ACE72 Edge: a GitLab installed under /gitlab signs in",
         sign(lab(pre="/gitlab", user={"username": "sub72", "name": "Sub"}) + "/gitlab") + "dump",
         lambda h, s: connected(s) == 1 and "sub72" in accounts(s)),
        ("ACE73 Edge: 250 repositories sent over three pages are all listed", sign(lab(projects=pages)) + OPEN + "x,dump",
         lambda h, s: len(set(re.findall(r"team/p\d+", field(s, "dialog")))) == 250),
        ("ACE74 Edge: two users of one server are two accounts",
         (lambda base: sign(base, "glpat-a") + sign(base, "glpat-b") + "dump")(
             lab(user=lambda req: {"username": "ana74" if "glpat-a" in bearer(req) else "bo74", "name": "N"})),
         lambda h, s: connected(s) == 2 and "ana74" in accounts(s) and "bo74" in accounts(s)),
        ("ACE75 Edge: a Bitbucket server that names the user only on its who-am-I page signs in as that user",
         sign(bitbucket(who=b"bob75\n", display="Bob Seventy"), "bb-any", "bitbucket") + "dump",
         lambda h, s: connected(s) == 1 and ":bob75 " in accounts(s) and "Bob Seventy" in accounts(s)),
        ("ACE76 Edge: a Bitbucket user whose page can't be read still signs in, without a display name",
         sign(bitbucket(header="solo76"), "bb-any", "bitbucket") + "dump", lambda h, s: connected(s) == 1 and ":solo76 " in accounts(s)),
        ("ACE77 Edge: thirty accounts in the file are all listed in a 700x500 window",
         with_file([account("u%d" % i, server="https://git%d.company.id" % i) for i in range(30)], "winsize:700:500,accounts,x,x,dump"),
         lambda h, s: accounts(s).count("SignedOut") == 30),
        ("ACE78 Edge: fields a newer version wrote into the accounts file don't hide the account",
         with_file([account("future78", avatar="a.png", scopes=["api"], two_factor={"on": True})], "accounts,x,dump"),
         lambda h, s: "future78" in accounts(s)),
        ("ACE79 Edge: an account saved as expired is listed as expired", with_file([account("exp79", "Expired", expired_on="20 Oct")], "accounts,x,dump"),
         lambda h, s: "exp79 Expired" in accounts(s)),
        ("ACE80 Edge: localhost and LOCALHOST are one server, one account",
         sign(local % "localhost") + sign(local % "LOCALHOST") + "dump", lambda h, s: accounts(s).count("one80") == 1 and connected(s) == 1),
        ("ACE81 Edge: signing in again after the name changed on the server shows the new name once",
         (lambda base: sign(base) + sign(base) + "dump")(lab(user=renamed)),
         lambda h, s: accounts(s).count("same81") == 1 and "New Name" in accounts(s)),
        ("ACE82 Edge: a repository with no default branch yet (empty) is listed and picked",
         sign(lab(projects=lambda req: [project("team/empty82", at(req, "team/empty82"), None)])) + OPEN + "dump",
         lambda h, s: 'clone_pick=Some("team/empty82")' in field(s, "dialog")),
    ]
    return C.run_cases(tmp, "accounts5", cases)


# ------------------------------------------------------------------ Updates

def files_server(root, cut_first=False, tls=None):
    """Serves the files in `root`. `cut_first`: a .zip stops halfway the first
    time and Range is never honoured (always the whole file). `tls`: (cert, key)."""
    seen, lock = set(), threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            full = os.path.join(root, self.path.split("?")[0].lstrip("/"))
            data = read(full, "rb") if os.path.isfile(full) else None
            self.send_response(200 if data is not None else 404)
            self.send_header("Content-Length", str(len(data or b"")))
            self.end_headers()
            with lock:
                first = cut_first and full.endswith(".zip") and full not in seen
                seen.add(full)
            if first:
                self.wfile.write(data[:len(data) // 2])
                self.wfile.flush()
                self.close_connection = True
            elif data:
                self.wfile.write(data)

        def log_message(self, *args):
            pass

    server = C.H.LocalServer(("127.0.0.1", 0), Handler)
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(*tls)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return ("https://localhost:%d" if tls else "http://127.0.0.1:%d") % server.server_address[1]


def update_cases(tmp):
    d = os.path.join(tmp, "ne", "upd5")
    served = os.path.join(d, "served")
    os.makedirs(served, exist_ok=True)
    release = os.path.join(C.H.ROOT, "target", "debug", "funnel-release" + C.H.EXE)
    if not os.path.exists(release):
        return [("updates5 U0 funnel-release is built", False, "", d)]
    key = os.path.join(d, "k.key")
    public = subprocess.run([release, "keygen", key], capture_output=True, text=True).stdout.strip()
    base, _ = C.H.update_server(served)
    paused_base, paused_seen = C.H.update_server(served)
    deaf = files_server(served, cut_first=True)
    secure = files_server(served, tls=C.make_cert(os.path.join(d, "certs")))
    # What the updater looks for after unpacking: the bundle on macOS, the executable elsewhere.
    mac = sys.platform == "darwin"
    APP = "Funnel.app" if mac else "funnel" + C.H.EXE
    if mac:
        plat = "macos-arm64" if os.uname().machine == "arm64" else "macos-x64"
    else:
        plat = "windows-x64" if os.name == "nt" else "linux-x64"
    inside = lambda folder="Funnel": folder + ("/Funnel.app/Contents/marker.txt" if mac else "/" + APP)
    app = inside()

    def archive(name, entries, fill=0):
        path = os.path.join(served, name)
        with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as z:
            for entry, text in entries:
                z.writestr(entry, text)
            if fill:  # doesn't compress, so a slow download lasts
                z.writestr("Funnel/Funnel.app/Contents/filler.bin" if mac else "Funnel/filler.bin",
                           bytes(random.Random(5).getrandbits(8) for _ in range(fill)))
        return name

    good = archive("good.zip", [(app, "new")])
    big = archive("big.zip", [(app, "new")], 1536 * 1024)
    sizes = {}

    def manifest(folder, zip_name=good, raw=None, name="latest.json", url=None, **over):
        os.makedirs(os.path.join(served, folder), exist_ok=True)
        out = os.path.join(served, folder, name)
        data = read(os.path.join(served, zip_name), "rb")
        sizes[folder] = len(data)
        entry = {"url": url or base + "/" + zip_name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
        entry.update(over.pop("entry", {}))
        m = {"version": "9.9.9", "channel": "stable", "date": "2026-12-01", "notes": "- n", "platforms": {plat: entry}}
        m.update(over)
        with open(out, "w", encoding="utf-8") as f:
            json.dump({k: v for k, v in m.items() if v is not None}, f)
        subprocess.run([release, "sign", out, key], check=True)
        if raw:
            write(out, raw(read(out)))

    manifest("ok")
    manifest("wrongchan", channel="beta")
    manifest("nightly", channel="nightly")
    # Signed as 9.9.9; a second "version" in front of it, for a reader that takes the first.
    manifest("twice", raw=lambda signed: '{"version": "99.0.0",' + signed.lstrip()[1:])
    manifest("noapp", archive("noapp.zip", [("Funnel/Read me first.txt", "no app in here")]))
    manifest("longer", entry={"size": len(read(os.path.join(served, good), "rb")) - 10})
    manifest("leadzero", version="09.9.9")
    manifest("slip", archive("slip.zip", [(app, "new"), ("../../escaped88.txt", "out"), ("Funnel/../../../escaped88b.txt", "out")]))
    manifest("nochannel", channel=None)
    manifest("deep", archive("deep.zip", [(inside("Funnel/inner"), "new")]))
    manifest("slowly", big, url=base + "/slow/" + big)  # not "slow": the server reads /slow/… as a speed
    manifest("paused", big, url=paused_base + "/slow/" + big)
    manifest("deaf", big, url=deaf + "/" + big)
    manifest("newer", version="9.9.10")
    manifest("race", big, url=base + "/slow/" + big, version="9.9.8")
    manifest("race", name="latest-beta.json", version="9.9.9-beta.1", channel="beta")

    def env(folder, **more):
        e = {"FUNNEL_UPDATE_URL": base + "/" + folder + "/", "FUNNEL_UPDATE_PUBKEY": public, "FUNNEL_UPDATE_NO_RELAUNCH": "1"}
        return {"env": dict(e, **more), "timeout": 90}

    st = lambda s: field(s, "update_state")
    everything = lambda s: st(s) + field(s, "update_latest") + field(s, "update_release")
    ready = lambda s, version="9.9.9": st(s) == 'Ready { version: "%s" }' % version
    updates = lambda h, *more: os.path.join(h, "updates", *more)
    staged = lambda h: read(updates(h, "staged.json"))
    check = "about,checkupdate,updatewait,x,dump"
    twice = "about,checkupdate,updatewait,x,updatewait,x,dump"
    again = "about,checkupdate,updatewait,x,updatewait,x,dump:first,resumeupdate,updatewait,x,dump"

    def with_staged(make, steps="x,about,x,dump"):
        def setup(home):
            text = make(home)
            write(updates(home, "staged.json"), text if isinstance(text, str) else json.dumps(text))
            return steps
        return setup

    def payload(home, where=("updates", "staged-99.0.0", APP)):
        path = os.path.join(home, *where)
        write(os.path.join(path, "keep.txt") if mac else path, "keep")  # a bundle is a folder, an executable a file
        return path

    def outside(home):
        installed = os.path.join(home, "installed", APP)
        write(os.path.join(installed, "Contents", "marker.txt") if mac else installed, "old")
        return {"version": "99.0.0", "payload": payload(home, ("precious",)), "notes": "- n"}

    def still_there(h, s):
        time.sleep(4)  # the installer waits for Funnel to quit, then moves things
        installed = os.path.join(h, "installed", APP)
        return (read(os.path.join(h, "precious", "keep.txt") if mac else os.path.join(h, "precious")) == "keep"
                and read(os.path.join(installed, "Contents", "marker.txt") if mac else installed) == "old")

    def part(size, text=b"junk"):
        def setup(home):
            n = size(sizes["ok"])
            write(updates(home, "funnel-9.9.9.part"), (text * (n // len(text) + 1))[:n], "wb")
            return again
        return setup

    def quit_while_paused(home):
        C.H.run_app(home, "about,checkupdate,x,x,pauseupdate,x,x", env=env("paused")["env"], timeout=90)
        return "x,x,x,x,x,updatewait,x,updatewait,x,dump"

    def skipped_before(home):
        C.H.run_app(home, "about,checkupdate,updatewait,x,skipupdate,x,x", env=env("ok")["env"], timeout=90)
        return twice

    def blocked(home):
        write(updates(home), "a file where the updates folder goes")
        return twice

    target = lambda name: {"FUNNEL_UPDATE_TARGET": os.path.join(tmp, "ne", "updates5", name, "installed", APP)}
    cases = [
        ("UPN71 Negative: a beta manifest put under the stable name isn't offered on Stable", check,
         lambda h, s: alive(s) and "9.9.9" not in everything(s), env("wrongchan")),
        ("UPN72 Negative: a channel this version doesn't know offers nothing", check,
         lambda h, s: alive(s) and "9.9.9" not in everything(s), env("nightly")),
        ("UPN73 Negative: a second, unsigned version written in front of the signed one is never offered", twice,
         lambda h, s: alive(s) and "99.0.0" not in everything(s) + staged(h), env("twice")),
        ("UPN74 Negative: a download with no Funnel in it isn't staged", twice,
         lambda h, s: "Damaged" in st(s) and staged(h) == "", env("noapp")),
        ("UPN75 Negative: a download longer than the manifest promised isn't installed", twice,
         lambda h, s: alive(s) and "Ready" not in st(s) and staged(h) == "", env("longer")),
        ("UPN76 Negative: a half-written staged.json isn't an update that is ready", with_staged(lambda home: '{"version": "99.0.0", "payl'),
         lambda h, s: alive(s) and "Ready" not in st(s), env("none")),
        ("UPN77 Negative: a staged update whose folder is gone isn't ready",
         with_staged(lambda home: {"version": "99.0.0", "payload": updates(home, "staged-99.0.0", APP), "notes": ""}),
         lambda h, s: alive(s) and "Ready" not in st(s), env("none")),
        ("UPN78 Negative: a staged update older than this version is cleaned up, not offered",
         with_staged(lambda home: {"version": "0.0.1", "payload": payload(home, ("updates", "staged-0.0.1", APP)), "notes": ""}),
         lambda h, s: alive(s) and "Ready" not in st(s) and not os.path.exists(updates(h)), env("none")),
        ("UPN79 Negative: a staged.json that points outside the updates folder is never moved into Funnel's place",
         with_staged(outside, "x,dump,restartupdate,x,x"), still_there, env("none", **target("UPN79"))),
        ("UPN80 Negative: Restart to update with nothing staged says so and keeps running", "about,restartupdate,x,dump",
         lambda h, s: "isn't there any more" in toasts(s), env("none")),
        ("UPN81 Negative: with a public key that isn't a key, a signed update isn't trusted", check,
         lambda h, s: alive(s) and "9.9.9" not in everything(s), env("ok", FUNNEL_UPDATE_PUBKEY="not-a-key")),
        ("UPN82 Negative: a version with a leading zero (09.9.9) is offered to nobody", check,
         lambda h, s: alive(s) and "Ready" not in st(s) and "Available" not in st(s), env("leadzero")),
        ("UPN83 Negative: an updates folder that is a file fails the download, no crash", blocked,
         lambda h, s: "Failed" in st(s) and read(updates(h)).startswith("a file"), env("ok")),
        ("UPN84 Negative: Skip this version with nothing offered remembers nothing", "about,skipupdate,x,dump",
         lambda h, s: "skipped:None" in field(s, "update_settings"), env("none")),
        ("UPN87 Negative: with certificate checks off for requests, an update server with a self-signed certificate still isn't trusted",
         settings_file({"verify_tls": False}, check), lambda h, s: alive(s) and "9.9.9" not in everything(s),
         env("ok", FUNNEL_UPDATE_URL=secure + "/ok/")),
        ("UPN88 Negative: a zip entry named ../../x isn't unpacked outside the updates folder", twice,
         lambda h, s: ready(s) and [p for p in glob.glob(os.path.join(tmp, "ne", "**", "escaped88*"), recursive=True)
                                    if os.sep + "updates" + os.sep not in p] == [], env("slip")),
        # ---- edge
        ("UPE71 Edge: a manifest with no channel is read as Stable", twice, lambda h, s: ready(s), env("nochannel")),
        ("UPE72 Edge: the staged update is the %s inside the archive" % (".app" if mac else "executable"), twice,
         lambda h, s: ready(s) and json.loads(staged(h) or "{}").get("payload", "").endswith(os.path.join("Funnel", APP)), env("ok")),
        ("UPE73 Edge: a leftover partial download bigger than the update is thrown away", part(lambda n: n + 500),
         lambda h, s: ready(s), env("ok")),
        ("UPE74 Edge: a leftover partial download of the right size but wrong bytes fails once, then Try again works",
         part(lambda n: n), lambda h, s: "Damaged" in st(read(os.path.join(h, "state-first.txt"))) and ready(s), env("ok")),
        ("UPE75 Edge: a download paused before quitting goes on with a Range request at the next start", quit_while_paused,
         lambda h, s: ready(s) and any(r != "bytes=0-" for r in paused_seen["ranges"]), env("paused")),
        ("UPE76 Edge: Skip while downloading stops it for good", "about,checkupdate,x,x,skipupdate,x,x,x,x,x,dump",
         lambda h, s: st(s).startswith("UpToDate") and 'skipped:Some("9.9.9")' in field(s, "update_settings") and staged(h) == "",
         env("slowly")),
        ("UPE77 Edge: switching to Beta in the middle of a Stable download ends with the beta ready",
         "about,checkupdate,x,x,updatechannel:beta,x,updatewait,x,updatewait,x,dump", lambda h, s: ready(s, "9.9.9-beta.1"), env("race")),
        ("UPE78 Edge: after 9.9.9 was skipped, 9.9.10 is offered", skipped_before, lambda h, s: ready(s, "9.9.10"), env("newer")),
        ("UPE79 Edge: Download with nothing checked yet checks first, then downloads", "about,resumeupdate,updatewait,x,updatewait,x,dump",
         lambda h, s: ready(s), env("ok")),
        ("UPE80 Edge: the update address without its last slash", twice, lambda h, s: ready(s), env("ok", FUNNEL_UPDATE_URL=base + "/ok")),
        ("UPE81 Edge: a server that ignores Range and sends everything again still gives a whole download", again,
         lambda h, s: "Network" in st(read(os.path.join(h, "state-first.txt"))) and ready(s), env("deaf")),
        ("UPE83 Edge: the app two folders deep in the archive is found", twice, lambda h, s: ready(s), env("deep")),
        ("UPE87 Edge: with automatic checks turned off in settings, nothing is checked at launch",
         settings_file({"update_auto_check": False}, "x,x,x,x,x,x,dump"),
         lambda h, s: st(s) == "Idle" and "checked:false" in field(s, "update_settings"), env("ok")),
        ("UPE89 Edge: a skipped version written with a v (v9.9.9) still isn't offered", settings_file({"update_skipped": "v9.9.9"}, check),
         lambda h, s: st(s).startswith("UpToDate"), env("ok")),
    ]
    return C.run_cases(tmp, "updates5", cases)


# ------------------------------------------------------------------- Layout

def number(state, key):
    m = re.search(r"Some\(([-\d.]+)\)", field(state, key))
    return float(m.group(1)) if m else None


def layout_cases(tmp):
    opened = "sample,tab:1,x,dump"
    open_ok = lambda h, s: alive(s) and "Get user" in tabs(s)
    settings = lambda h: read(os.path.join(h, "settings.json"))
    saved = lambda h: json.loads(settings(h) or "{}")
    divx, divy = (lambda s: number(s, "divider_x")), (lambda s: number(s, "divider_y"))
    width = lambda s: number(s, "sidebar_width")
    cut = '{"sidebar_width": 300, "response_below": true, "timeout_se'
    zoom_in = ",".join(["key:cmd+Plus"] * 40)

    def with_home(make, steps):
        def setup(home):
            text = make(home)
            write(os.path.join(home, "settings.json"), text if isinstance(text, str) else json.dumps(text))
            return steps
        return setup

    def a_folder(home):
        write(os.path.join(home, "settings.json", "inside.txt"), "kept")
        return opened

    def read_only(home):
        ro = os.path.join(home, "ro")
        os.makedirs(ro)
        C.no_write(ro)
        write(os.path.join(home, "settings.json"), json.dumps({"workspace_dir": ro}))
        return "sample,x,x,dump"

    def said_so(h, s):
        C.allow(os.path.join(h, "ro"))
        return alive(s) and (toasts(s) != "[]" or "an't" in field(s, "status"))

    def below_only(home):
        write(os.path.join(home, "settings.json"), json.dumps({"pane_split": 0.4, "pane_split_below": 0.3, "response_below": True}))
        y = divy(C.H.run_app(home, "sample,tab:1,x,dump"))
        return "tab:1,x,dblclick:700:%d,x,x,dump" % (y or 0)

    cases = [
        ("LYN71 Negative: keeping history for 999999999 days in settings doesn't stop the app from opening",
         settings_file({"history_days": 999999999}, opened), open_ok),
        ("LYN72 Negative: an update channel from a newer version (nightly) doesn't put every other setting back to its default",
         settings_file({"update_channel": "nightly", "response_below": True, "sidebar_width": 300}, opened),
         lambda h, s: open_ok(h, s) and field(s, "response_below").startswith("true") and "saved=Some(300.0)" in field(s, "sidebar_width")),
        ("LYN73 Negative: a settings file cut off in the middle is kept aside byte for byte and the app opens",
         settings_file(cut, opened),
         lambda h, s: open_ok(h, s) and [read(p) for p in glob.glob(os.path.join(h, "settings.json.*.bad"))] == [cut]),
        ("LYN74 Negative: a folder named settings.json doesn't stop the app and what is in it stays", a_folder,
         lambda h, s: open_ok(h, s) and [read(p) for p in glob.glob(os.path.join(h, "settings.json*", "inside.txt"))] == ["kept"]),
        ("LYN75 Negative: an empty settings file doesn't stop the app, and a change is saved again",
         settings_file("", "sample,tab:1,responsebelow:on,x,x,dump"),
         lambda h, s: open_ok(h, s) and saved(h).get("response_below") is True),
        ("LYN76 Negative: a message count above four billion isn't turned into 0 by opening Settings",
         settings_file({"ws_keep_messages": 4294967296}, "sample,settings,x,reopentabs:off,x,x,dump"),
         lambda h, s: saved(h).get("ws_keep_messages") == 4294967296),
        ("LYN77 Negative: folders remembered as closed that aren't in the workspace any more close nothing",
         with_home(lambda home: {"tree_collapsed": [{"workspace": ws(home), "folders": ["gone-1", "gone-2"]}]}, opened),
         lambda h, s: open_ok(h, s) and field(s, "collapsed") == "[]"),
        ("LYN79 Negative: a divider saved at 0% still leaves the request pane 320 points", settings_file({"pane_split": 0}, opened),
         lambda h, s: open_ok(h, s) and divx(s) is not None and 328 + 319 <= divx(s) <= 1280 - 319),
        ("LYN80 Negative: a divider saved at 100% still leaves the response pane 320 points", settings_file({"pane_split": 1}, opened),
         lambda h, s: open_ok(h, s) and divx(s) is not None and 328 + 319 <= divx(s) <= 1280 - 319),
        ("LYN81 Negative: with the response below, a divider saved at 0% keeps both panes in a 1024x640 window",
         settings_file({"response_below": True, "pane_split_below": 0}, "sample,winsize:1024:640,tab:1,x,x,dump"),
         lambda h, s: open_ok(h, s) and divy(s) is not None and 160 <= divy(s) <= 640 - 160),
        ("LYN87 Negative: a megabyte of text where the last remote was remembered doesn't stop the Git page",
         with_home(lambda home: {"git_disconnected": [{"workspace": ws(home), "last_remote": "r" * 1000000}]}, "sample,git,x,x,dump"),
         lambda h, s: alive(s) and "not_a_repo=true" in s and "r" * 1000 in settings(h)),
        ("LYN88 Negative: a workspace folder that can't be written says so and keeps running", read_only, said_so),
        # Slow in a debug build: each of the last steps draws every letter again, five times as large.
        # About 260 s alone, longer beside other cases.
        ("LYN89 Negative: zooming in with Cmd and + forty times (500%, a window narrower than the sidebar) doesn't stop the app",
         "sample,tab:1,x," + zoom_in + ",x,dump", open_ok, {"timeout": 600}),
        # ---- edge
        ("LYE71 Edge: at 150% the sidebar, the divider and the window's edge stay in that order",
         settings_file({"ui_scale": 1.5}, opened),
         lambda h, s: open_ok(h, s) and divx(s) is not None and 328 + 150 <= divx(s) <= 1280 / 1.5 - 150),
        ("LYE72 Edge: at 200% with the response below in the smallest window, the divider is inside it",
         settings_file({"ui_scale": 2, "response_below": True}, "sample,winsize:512:320,tab:1,x,x,dump"),
         lambda h, s: open_ok(h, s) and divy(s) is not None and 0 < divy(s) < 320),
        ("LYE73 Edge: the sidebar keeps its dragged width after a visit to Settings",
         "sample,x,drag:328:400:420:400,x,settings,x,history,x,x,dump", lambda h, s: width(s) is not None and abs(width(s) - 356) <= 4),
        ("LYE77 Edge: the smallest window with the widest sidebar and the response below still shows the tab and both panes",
         settings_file({"sidebar_width": 480, "response_below": True}, "sample,winsize:1024:640,tab:1,x,x,dump"),
         lambda h, s: open_ok(h, s) and field(s, "active_tab_visible") == "true" and divy(s) is not None and abs(width(s) - 480) < 2),
        ("LYE78 Edge: one changed setting leaves the others in the file as they were",
         settings_file({"timeout_secs": 45, "history_days": 7, "ws_keep_messages": 123, "sidebar_width": 300},
                       "sample,responsebelow:on,x,x,dump"),
         lambda h, s: [saved(h).get(k) for k in ("timeout_secs", "history_days", "ws_keep_messages", "sidebar_width", "response_below")]
         == [45, 7, 123, 300.0, True]),
        ("LYE83 Edge: the Terminal stays open when the window shrinks to 700x500",
         "sample,tests,x,terminal:open,x,winsize:700:500,x,x,dump", lambda h, s: alive(s) and "terminal_open=true" in s),
        ("LYE84 Edge: a double-click on the divider of the response below resets that one, not the side-by-side one", below_only,
         lambda h, s: field(s, "response_below") == "true pane_split_below=None" and field(s, "pane_split") == "Some(0.4)"),
        ("LYE90 Edge: the sidebar dragged to its widest in a 1024-wide window keeps the active tab in view",
         "sample,tab:1,tab:2,tab:3,winsize:1024:640,x,drag:328:400:900:400,x,x,dump",
         lambda h, s: width(s) is not None and 479 <= width(s) <= 481 and field(s, "active_tab_visible") == "true"),
        ("LYE99 Edge: six quick changes leave one whole settings file and no temporary files",
         "sample,responsebelow:on,responsebelow:off,reopentabs:off,reopentabs:on,responsebelow:on,reopentabs:off,x,x,dump",
         lambda h, s: (saved(h).get("response_below"), saved(h).get("reopen_tabs")) == (True, False)
         and glob.glob(os.path.join(h, ".settings.json*")) == []),
        ("LYE100 Edge: zooming out with Cmd and - ten times keeps the tabs", "sample,tab:1,x," + ",".join(["key:cmd+Minus"] * 10) + ",x,dump",
         lambda h, s: open_ok(h, s) and divx(s) is not None),
        ("LYE101 Edge: Cmd and + three times, then Cmd 0, puts the divider back where it was",
         "sample,tab:1,x,key:cmd+Plus,key:cmd+Plus,key:cmd+Plus,x,key:cmd+0,x,dump",
         lambda h, s: open_ok(h, s) and divx(s) is not None and abs(divx(s) - 842) <= 3),
    ]
    return C.run_cases(tmp, "layout5", cases)


# ------------------------------------------------------- Palette and search

def palette_cases(tmp):
    base, rec = C.neg_server()
    choose = lambda text: "palette,x,typetext:%s,x,key:Enter,x," % text
    pick = lambda text, before="sample,", after="": before + choose(text) + after + "dump"
    section = lambda s: field(s, "section")
    shop = lambda s: names(s, "Shop Backend")
    saved = lambda h: C.read_all(files(h))
    slow = lambda req: (time.sleep(2.5), {"username": "late74", "name": "Late"})[1]
    down = lambda n: ",".join(["key:ArrowDown"] * n)
    pasted = lambda home: "sample,palette,x,pastetext:%s,x,key:Enter,x,dump" % write(os.path.join(home, "long.txt"), "get user " * 22000)

    def twin(home):
        seed(home, "other.yaml", collection_yaml("Other", request_yaml("Get user", "http://other.test/u71")))
        return pick("get user other", "sample,x,")

    cases = [
        ("PLN71 Negative: Switch environment with no environment switches nothing and says why",
         pick("Switch environment", "sample,env,deleteallenvs,x,"), lambda h, s: field(s, "env") == "None" and "No environments" in toasts(s)),
        ("PLN72 Negative: Run test picked again while the test runs starts no second run",
         "sample,tab:1,seturl:%s/delay/8?p72,x,newtest,close,addtest:1,tests,x," % base + choose("Run test") + choose("Run test")
         + "testwait,x,x,dump",
         lambda h, s: len(rec.hits("p72")) == 1 and len(C.json_list(field(s, "runs"))) == 1),
        ("PLN73 Negative: Git: Pull from the palette during a merge is refused and the merge stays open",
         seeded(tmp, "x,x,x," + choose("Git: Pull") + "gitwait,x,dump", conflict),
         lambda h, s: "Finish or abort the merge first" in toasts(s) and os.path.exists(os.path.join(ws(h), ".git", "MERGE_HEAD"))),
        ("PLN74 Negative: the palette opened over a sign-in that is being checked leaves no account the list doesn't show",
         "signin:gitlab:%s,x,x,signintoken:glpat-any,signinstart,palette,x,key:Escape,x,x,x,x,accounts,x,dump" % host(gitlab(user=slow))[0],
         lambda h, s: alive(s) and ("late74" in read(os.path.join(h, "accounts.json"))) == ("late74" in field(s, "accounts"))),
        ("PLN75 Negative: the palette opened over a half-typed rename, then Escape, renames nothing",
         "sample,askrenamecol:Shop Backend,x,palette,x,key:Escape,x,x,dump",
         lambda h, s: field(s, "dialog") == "none" and "collection Shop Backend =" in s and "name: Shop Backend" in saved(h)),
        ("PLN76 Negative: Enter twice on Duplicate request makes one copy and sends nothing",
         "sample,tab:1,x,palette,x,typetext:Duplicate request,x,key:Enter,key:Enter,x,x,dump",
         lambda h, s: len(shop(s)) == 6 and field(s, "history") == "0"),
        ("PLN79 Negative: Reload workspace from disk right after an edit doesn't lose the edit",
         pick("Reload workspace from disk", "sample,tab:1,seturl:http://x.test/kept79,", "x,"),
         lambda h, s: "kept79" in field(s, "req") and "kept79" in saved(h)),
        ("PLN80 Negative: Close all tabs right after an edit still saves the edit",
         pick("Close all tabs", "sample,tab:1,seturl:http://x.test/kept80,", "x,x,"), lambda h, s: tabs(s) == [] and "kept80" in saved(h)),
        ("PLN82 Negative: New folder with no collection to put it in doesn't crash or leave a rename open on nothing",
         pick("New folder", "", "x,"), lambda h, s: alive(s) and ("tree " in s or field(s, "dialog") == "none")),
        ("PLN86 Negative: 200 KB pasted into the palette doesn't hang it", pasted, lambda h, s: alive(s), {"timeout": 150}),
        ("PLN90 Negative: Copy as cURL picked on a gRPC tab copies or says why it can't, not nothing", pick("Copy as cURL"),
         lambda h, s: field(s, "active") == 'Some("SayHello")' and toasts(s) != "[]"),
        # ---- edge
        ("PLE71 Edge: two requests with one name: adding the collection's name opens the one in that collection", twin,
         lambda h, s: "other.test/u71" in field(s, "req")),
        # "tools:" matches the four tools and nothing else: no other command has a colon after those letters.
        ("PLE72 Edge: Arrow down past the last match stays on the last one", "sample,palette,x,typetext:tools:,x," + down(10) + ",key:Enter,x,dump",
         lambda h, s: section(s) == "Tools" and field(s, "tool").startswith("Encode")),
        ("PLE73 Edge: Arrow up on the first match stays on the first one",
         "sample,history,x,palette,x,typetext:go to,x,key:ArrowUp,key:ArrowUp,key:Enter,x,dump", lambda h, s: section(s) == "Collections"),
        ("PLE74 Edge: typing more after an arrow goes back to the first match",
         "sample,palette,x,typetext:go to,x," + down(2) + ",typetext: t,x,key:Enter,x,dump", lambda h, s: section(s) == "Tests"),
        ("PLE75 Edge: spaces around what is typed don't matter", pick("  Get user  "), lambda h, s: field(s, "active") == 'Some("Get user")'),
        ("PLE76 Edge: Reopen closed tab after Close all brings every tab back, and twice more adds none",
         "sample,tab:1,tab:2,tab:3,x,closeall,x," + choose("Reopen closed tab") * 3 + "dump",
         lambda h, s: tabs(s) == ["SayHello", "Get user", "Create session", "Logout"]),
        ("PLE77 Edge: Duplicate request twice gives two copies and leaves the original as it was",
         "sample,tab:1,x," + choose("Duplicate request") + "tab:1,x," + choose("Duplicate request") + "x,dump",
         lambda h, s: len(shop(s)) == 7 and shop(s).count("Get user") == 1 and sum(n.startswith("Get user copy") for n in shop(s)) == 2),
        ("PLE78 Edge: Git: Show commits from the palette opens the Git page with the commits",
         seeded(tmp, "x,tab:1,x,x," + choose("Git: Show commits") + "x,dump"),
         lambda h, s: section(s) == "Git" and '("one"' in field(s, "git_commits")),
        ("PLE79 Edge: Git: Commit changes from the palette opens the Git page on the changes",
         seeded(tmp, "x,tab:1,seturl:http://x.test/e79,x,x," + choose("Git: Commit changes") + "gitwait,x,dump"),
         lambda h, s: section(s) == "Git" and "M GET Get user" in field(s, "git_changes")),
        ("PLE80 Edge: Connect Git repository from the palette opens Connect when there is no repository",
         pick("Connect Git repository", "sample,x,x,", ""), lambda h, s: field(s, "dialog").startswith("git-connect")),
        ("PLE81 Edge: Tools: File to Base64 from the palette opens that tool", pick("Tools: File to Base64"),
         lambda h, s: section(s) == "Tools" and field(s, "tool").startswith("Encode")),
        ("PLE82 Edge: Copy report summary from the palette with a test report open says it copied",
         "sample,tab:1,seturl:%s/ple82,x,newtest,close,addtest:1,x,runtest,testwait,x," % base + choose("Copy report summary") + "dump",
         lambda h, s: len(rec.hits("/ple82")) == 1 and "opied" in toasts(s)),
        ("PLE83 Edge: of two environments where one name starts the other, the longer name typed picks the longer one",
         "sample,env,newenv,x,envform:name:Staging EU,createenv,x,useenv:Local,x," + choose("use environment staging eu") + "dump",
         lambda h, s: field(s, "env") == 'Some("Staging EU")'),
        ("PLE84 Edge: New test from the palette makes one test", pick("New test", after="x,"),
         lambda h, s: len(re.findall(r'\("', field(s, "suites"))) == 1),
        ("PLE85 Edge: an accented name typed in capitals (RÉSUMÉ) finds Résumé API",
         "sample,tab:1,renamereq:Résumé API,x,x,tab:2,x," + choose("RÉSUMÉ") + "dump", lambda h, s: field(s, "active") == 'Some("Résumé API")'),
        ("PLE86 Edge: istanbul typed in small letters finds İstanbul API",
         "sample,tab:1,renamereq:İstanbul API,x,x,tab:2,x," + choose("istanbul") + "dump",
         lambda h, s: field(s, "active") == 'Some("İstanbul API")'),
        ("PLE87 Edge: Use environment from the palette says which one is used now, as every other way does",
         "sample,x," + choose("use environment production") + "dump",
         lambda h, s: field(s, "env") == 'Some("Production")' and "Now using Production" in toasts(s)),
    ]
    return C.run_cases(tmp, "palette5", cases)


GROUPS = [
    ("ne5_git", ("git", "ne5", "negative", "edge"), git_cases),
    ("ne5_accounts", ("accounts", "account", "ne5", "negative", "edge"), account_cases),
    ("ne5_updates", ("update", "updates", "ne5", "negative", "edge"), update_cases),
    ("ne5_layout", ("layout", "ne5", "negative", "edge"), layout_cases),
    ("ne5_palette", ("palette", "search", "ne5", "negative", "edge"), palette_cases),
]
