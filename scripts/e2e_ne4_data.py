"""A fourth round of negative and edge cases, part 2 of 3: what is kept
(collections, environments, capture, scripts, saved examples, tabs,
History). See e2e_ne4_requests.py."""

import base64
import datetime
import glob
import hashlib
import hmac
import json
import os
import uuid

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write
from e2e_ne4_requests import (TABS4, W, alive, collection_yaml, failed, files, kept, more_server, request_yaml, resp, seed,
                              settings_file, tabs, toasts)


def restart(home, steps="x,dump"):
    return C.H.run_app(home, steps)


def line(state, name):
    return next((l for l in state.splitlines() if l.startswith("collection %s =" % name)), "")


def names(state, name):
    return C.json_list(line(state, name).split(" = ", 1)[-1])


def everything(folder):
    return [p for p in glob.glob(os.path.join(folder, "**", "*"), recursive=True) if os.path.isfile(p)]


# -------------------------------------------------------------- Collections

def collection_cases(tmp):
    def seeded(name, text, steps="x,dump", mode="w"):
        def setup(home):
            seed(home, name, text, mode)
            return steps
        return setup

    def pair(steps):
        def setup(home):
            seed(home, "a60.yaml", collection_yaml("A60", request_yaml("a60req")))
            seed(home, "b60.yaml", collection_yaml("B60", request_yaml("b60req")))
            return steps
        return setup

    def junk(home):
        seed(home, "good59.yaml", collection_yaml("Good59", request_yaml("g59")))
        for i in range(60):
            seed(home, "note%d.txt" % i, "not a collection")
            seed(home, "old%d.yaml.bak" % i, "id: x\nname: Old\n")
        seed(home, "Thumbs.db", bytes(range(256)), "wb")
        seed(home, ".DS_Store", bytes(range(256)), "wb")
        return "x,dump"

    def not_a_folder(home):
        write(os.path.join(home, "workspace", "collections"), "not a folder")
        return "x,x,dump"

    def with_other(steps):
        def setup(home):
            seed(home, "other.yaml", collection_yaml("Other", request_yaml("o1")))
            return steps
        return setup

    same = str(uuid.uuid4())
    twice = collection_yaml("Twice", ("- node: request\n  id: %s\n  name: t%%d\n  protocol: http\n  method: GET\n  url: 'http://x.test/'\n" % same) % 1
                            + ("- node: request\n  id: %s\n  name: t%%d\n  protocol: http\n  method: GET\n  url: 'http://x.test/'\n" % same) % 2)
    bad_id = "id: not-a-uuid\nname: BadId\nnodes: []\n"
    null_children = collection_yaml("NullKids", "- node: folder\n  id: %s\n  name: F\n  children:\n" % uuid.uuid4())
    fetch = collection_yaml("Fetch", request_yaml("f1").replace("method: GET", "method: FETCH"))
    number_url = collection_yaml("NumUrl", request_yaml("n1").replace("url: 'http://127.0.0.1:9/x'", "url: 42"))
    bomb = "a: &a [x, x, x, x, x, x, x, x, x]\n" + "".join(
        "%s: &%s [%s]\n" % (c, c, ", ".join("*" + p for _ in range(9))) for p, c in zip("abcdefgh", "bcdefghi")) + "id: *i\nname: Bomb\nnodes: []\n"
    latin = b"id: " + str(uuid.uuid4()).encode() + b"\nname: caf\xe9\nnodes: []\n"
    flow = collection_yaml("Flow", "- {node: request, id: %s, name: f1, protocol: http, method: GET, url: 'http://x.test/'}\n" % uuid.uuid4())
    document = "---\n" + collection_yaml("Doc", request_yaml("d1")) + "...\n"
    spaced = collection_yaml("Spaced", request_yaml("s1")).replace("\n", "   \n")
    big = collection_yaml("Big", "".join(request_yaml("r%d" % i) for i in range(5000)))
    rename3 = lambda a, b, c: "sample,tab:1,renamereq:%s,x,tab:2,renamereq:%s,x,tab:3,renamereq:%s,x,x,x" % (a, b, c)
    back = lambda *wanted: (lambda h, s: all(w in names(restart(h), "Shop Backend") for w in wanted))
    cases = [
        ("CN51 Negative: a collection whose id isn't an id is left as it was", seeded("badid.yaml", bad_id), kept("badid.yaml", bad_id)),
        ("CN52 Negative: the same request id twice in a file: both requests stay, in one file, also after a restart",
         seeded("twice.yaml", twice),
         lambda h, s: (lambda again: names(again, "Twice") == ["t1", "t2"] and len(files(h)) == 1
                       and sum(1 for l in again.splitlines() if l.startswith("collection ")) == 1)(restart(h))),
        ("CN53 Negative: a folder with no children at all doesn't crash, the file is kept", seeded("nullkids.yaml", null_children),
         lambda h, s: alive(s) and kept("nullkids.yaml", null_children)(h, s)),
        ("CN54 Negative: a method Funnel doesn't know leaves the file as it was", seeded("fetch.yaml", fetch), kept("fetch.yaml", fetch)),
        ("CN55 Negative: a URL that is a number doesn't rewrite the file", seeded("numurl.yaml", number_url), kept("numurl.yaml", number_url)),
        ("CN56 Negative: a YAML that unfolds into millions of items doesn't hang", seeded("bomb.yaml", bomb),
         lambda h, s: alive(s) and kept("bomb.yaml", bomb)(h, s)),
        ("CN57 Negative: a folder named like a collection file doesn't crash",
         lambda home: (os.makedirs(os.path.join(home, "workspace", "collections", "dir.yaml"), exist_ok=True), "x,dump")[1],
         lambda h, s: alive(s)),
        ("CN58 Negative: a file where the collections folder should be doesn't stop the app", not_a_folder, lambda h, s: alive(s)),
        ("CN59 Negative: notes, backups and Thumbs.db beside the collections are ignored", junk,
         lambda h, s: sum(1 for l in s.splitlines() if l.startswith("collection ")) == 1 and '"g59"' in line(s, "Good59")),
        ("CN60 Negative: renaming a collection to another one's name loses neither file",
         pair("x,askrenamecol:B60,x,renameto:A60,x,x,x,dump"),
         lambda h, s: len(files(h)) == 2 and "a60req" in C.read_all(files(h)) and "b60req" in C.read_all(files(h))),
        ("CN61 Negative: a collection renamed to CON keeps its request on disk",
         seeded("c61.yaml", collection_yaml("C61", request_yaml("c61req")), "x,askrenamecol:C61,x,renameto:CON,x,x,x"),
         lambda h, s: "c61req" in C.read_all(files(h)) and '"c61req"' in line(restart(h), "CON")),
        ("CN62 Negative: a name ending in a dot keeps its request on disk",
         seeded("c62.yaml", collection_yaml("C62", request_yaml("c62req")), "x,askrenamecol:C62,x,renameto:Trail.,x,x,x"),
         lambda h, s: "c62req" in C.read_all(files(h)) and "c62req" in restart(h)),
        ("CN63 Negative: a name that isn't UTF-8 leaves the file as it was", seeded("latin.yaml", latin, mode="wb"), kept("latin.yaml", latin)),
        ("CN64 Negative: a file named by hand, changed in Funnel, is still one collection after a restart",
         seeded("mine.yaml", collection_yaml("Mine64", request_yaml("m64")), "x,renamecol:Mine64:Mine 64b,x,x,x"),
         lambda h, s: (lambda again: sum(1 for l in again.splitlines() if l.startswith("collection ")) == 1
                       and '"m64"' in line(again, "Mine 64b") and len(files(h)) == 1)(restart(h))),
        ("CN65 Negative: a .yml collection named by hand, deleted in Funnel, doesn't come back",
         seeded("gone.yml", collection_yaml("Gone65", request_yaml("g65")), "x,deletecol:Gone65,x,confirm,x,x,x"),
         lambda h, s: (lambda again: "g65" not in again and files(h, pattern="*.y*ml") == [])(restart(h))),
        ("CN66 Negative: a newer version's fields stay through two edits and a restart, in one file",
         seeded("newer66.yaml", collection_yaml("Newer66", request_yaml("n66", extra="  x_retry: 3\n")) + "x_shared_with:\n- team-a\n",
                "x,tab:0,renamereq:n66b,x,x,x"),
         lambda h, s: (lambda again: '"n66c"' in line(again, "Newer66") and len(files(h)) == 1
                       and all(t in C.read_all(files(h)) for t in ("x_retry: 3", "x_shared_with:", "- team-a", "name: n66c")))(
                           restart(h, "x,tab:0,renamereq:n66c,x,x,x,dump"))),
        ("CN67 Negative: deleting the request takes its newer field along, the collection's stays",
         seeded("newer67.yaml", collection_yaml("Newer67", request_yaml("n67a", extra="  x_retry: 3\n") + request_yaml("n67b"))
                + "x_shared_with:\n- team-a\n", "x,tab:0,delete,confirm,x,x,x"),
         lambda h, s: (lambda again: names(again, "Newer67") == ["n67b"] and len(files(h)) == 1
                       and "x_retry" not in C.read_all(files(h)) and "x_shared_with:" in C.read_all(files(h)))(restart(h))),
        # ---- edge
        ("CE51 Edge: an Arabic and emoji collection name is there after a restart", "sample,renamecol:Shop Backend:متجر 🚀,x,x,x",
         lambda h, s: '"Get user"' in line(restart(h), "متجر 🚀")),
        ("CE52 Edge: a request written in YAML's one-line style loads", seeded("flow.yaml", flow), lambda h, s: '"f1"' in line(s, "Flow")),
        ("CE53 Edge: a file with --- at the start and ... at the end loads", seeded("doc.yaml", document), lambda h, s: '"d1"' in line(s, "Doc")),
        ("CE54 Edge: spaces at the end of every line", seeded("spaced.yaml", spaced), lambda h, s: '"s1"' in line(s, "Spaced")),
        ("CE55 Edge: requests named 123, true and null keep those names", rename3("123", "true", "null"), back("123", "true", "null")),
        ("CE56 Edge: names that start like YAML syntax (# : -)", rename3("# hash", ": colon", "- dash"), back("# hash", ": colon", "- dash")),
        ("CE57 Edge: names in brackets, braces and with a star", rename3("[x]", "{y}", "*star"), back("[x]", "{y}", "*star")),
        ("CE58 Edge: names with quotes and a backslash", rename3("'single", '"double', "back\\slash"), back("'single", '"double', "back\\slash")),
        ("CE59 Edge: a new folder and a request made in it are there after a restart", "sample,newin:folder,x,newin:http,x,x,x",
         lambda h, s: len(names(restart(h), "Shop Backend")) == 6),
        ("CE60 Edge: Duplicate request from the palette makes a second one",
         "sample,tab:1,x,palette,x,typetext:Duplicate request,x,key:Enter,x,x,dump",
         lambda h, s: sum("Get user" in n for n in names(s, "Shop Backend")) == 2),
        ("CE61 Edge: a collection of 5000 requests loads", seeded("big.yaml", big), lambda h, s: len(names(s, "Big")) == 5000, {"timeout": 180}),
        ("CE62 Edge: a request moved to another collection is still there after a restart",
         with_other("sample,moveto:Logout:Other,x,x,x"),
         lambda h, s: (lambda again: "Logout" in names(again, "Other") and "Logout" not in names(again, "Shop Backend"))(restart(h))),
        ("CE63 Edge: a folder deleted and brought back with Undo is there after a restart", "sample,deletefolder,x,confirm,x,undo,x,x,x",
         lambda h, s: "SayHello" in names(restart(h), "Shop Backend")),
        ("CE64 Edge: Undo after a delete and then a rename still brings the request back",
         "sample,tab:1,delete,x,confirm,x,renamecol:Shop Backend:Shop64,x,undo,x,x,dump", lambda h, s: "Get user" in names(s, "Shop64")),
        ("CE65 Edge: Collapse all is kept over a restart, Expand all opens them again", "sample,foldall,x,x,x",
         lambda h, s: "[Shop Backend]" in field(restart(h), "collapsed") and field(restart(h, "unfoldall,x,dump"), "collapsed") == "[]"),
    ]
    return C.run_cases(tmp, "collections4", cases)


# ------------------------------------------------------------- Environments

def env_cases(tmp):
    base, rec = more_server()

    def dotenv(name, text, extra="", mode="w"):
        def setup(home):
            return "sample,env,x,importdotenv:%s,x%s,dump" % (write(os.path.join(home, name), text, mode), extra)
        return setup

    def export(steps, name="out.env"):
        def setup(home):
            return steps.replace("{out}", os.path.join(home, name))
        return setup

    def tampered(change):
        """A locked export made by one session, damaged, then opened by another."""
        def setup(home):
            out = os.path.join(home, "locked.env")
            C.H.run_app(os.path.join(home, "maker"), "sample,env,x,askexport,exportpassword:right-pw,exportto:%s,x,x,dump" % out)
            data = open(out, "rb").read()
            write(out, change(data), "wb")
            return "sample,env,x,setvalue:api=changed,x,importdotenv:%s,x,unlockpw:right-pw,x,x,dump" % out
        return setup

    def to_folder(home):
        os.makedirs(os.path.join(home, "afolder"), exist_ok=True)
        return "sample,env,x,askexport,exportsecrets:off,exportto:%s,x,x,dump" % os.path.join(home, "afolder")

    def flip(data):
        at = len(data) - 12
        return data[:at] + bytes([data[at] ^ 1]) + data[at + 1:]

    out = lambda h, name="out.env": os.path.join(h, name)
    written = lambda h: C.H.read(out(h)) if os.path.exists(out(h)) else None
    vals = lambda s: field(s, "variables_values")
    envs = lambda s: C.json_list(field(s, "envs"))
    variables = lambda s: field(s, "variables")
    page = lambda s: field(s, "env_view")
    roundtrip = "a \"q\" b\\c #d =e"
    cases = [
        ("EVN51 Negative: a variable can't be named $randomInt", "sample,env,newvar,varform:name:$randomInt,varform:value:1,addvar,x,dump",
         lambda h, s: "$randomInt" not in variables(s)),
        ("EVN52 Negative: a line break in a variable name is refused", "sample,env,newvar,varform:name:a\nb,varform:value:1,addvar,x,dump",
         lambda h, s: alive(s) and "a\\nb" not in variables(s)),
        ("EVN53 Negative: an environment named with only a tab isn't made", "sample,env,newenv,envform:name:\t,createenv,x,dump",
         lambda h, s: len(envs(s)) == 3),
        ("EVN54 Negative: an export with two different passwords writes nothing",
         export("sample,env,x,askexport,exportsecrets:on,exportpassword:pw-one,exportrepeat:pw-two,exportto:{out},x,x,dump"),
         lambda h, s: written(h) is None),
        ("EVN55 Negative: a locked export with an empty password writes nothing",
         export("sample,env,x,askexport,exportsecrets:on,exportpassword:,exportto:{out},x,x,dump"), lambda h, s: written(h) is None),
        ("EVN56 Negative: an export without secrets leaves the secret's value out",
         export("sample,env,x,askexport,exportsecrets:off,exportto:{out},x,x,dump"),
         lambda h, s: written(h) is not None and "staging-token-3f1a" not in written(h)),
        ("EVN57 Negative: an export onto a folder doesn't crash or replace the folder", to_folder,
         lambda h, s: alive(s) and os.path.isdir(os.path.join(h, "afolder"))),
        ("EVN58 Negative: a locked export cut in half imports nothing", tampered(lambda d: d[:len(d) // 2]), lambda h, s: "api=changed" in vals(s)),
        ("EVN59 Negative: a locked export with one byte changed imports nothing", tampered(flip), lambda h, s: "api=changed" in vals(s)),
        ("EVN60 Negative: a protected environment asks before a DELETE and sends nothing yet",
         "sample,useenv:Production,x,tab:3,seturl:%s/evn60,send,x,x,dump" % base,
         lambda h, s: field(s, "dialog").startswith("confirm-production") and rec.hits("/evn60") == []),
        ("EVN61 Negative: a variable added after every environment was deleted doesn't crash",
         "sample,env,deleteallenvs,x,newvar,varform:name:v61,varform:value:1,addvar,x,dump", lambda h, s: alive(s)),
        ("EVN62 Negative: with no environment a {{variable}} isn't sent empty",
         "sample,useenv:none62,x,tab:1,seturl:%s/evn62/{{token}},send,x,x,dump" % base, lambda h, s: alive(s) and rec.hits("/evn62") == []),
        ("EVN63 Negative: a .env name with a space isn't added as such", dotenv("n63.env", "MY VAR=1\nGOOD63=2\n"),
         lambda h, s: "MY VAR" not in variables(s) and "GOOD63" in variables(s)),
        # ---- edge
        ("EVE51 Edge: spaces around a typed value aren't lost with the value", "sample,env,setvalue:api=  v51  ,x,dump",
         lambda h, s: "api=  v51  " in vals(s) or '"api=v51"' in vals(s)),
        ("EVE52 Edge: a 1 MB value from a .env is kept whole", dotenv("e52.env", "BIG52=" + "v" * 1000000 + "\n"),
         lambda h, s: "BIG52=" + "v" * 1000000 in vals(s)),
        ("EVE53 Edge: quotes, a backslash, # and = survive an export and an import",
         export("sample,env,setvalue:api=%s,x,askexport,exportsecrets:off,exportto:{out},x,setvalue:api=gone,x,importdotenv:{out},x,x,dump"
                % roundtrip), lambda h, s: ("api=" + roundtrip).replace("\\", "\\\\").replace('"', '\\"') in vals(s)),
        ("EVE54 Edge: a Global is used when no environment has that name",
         "sample,env,viewenv:Globals,x,newvar,varform:name:g54,varform:value:gv54,addvar,x,tab:1,seturl:%s/eve54/{{g54}},send%s,dump" % (base, W),
         lambda h, s: len(rec.hits("/eve54/gv54")) == 1),
        ("EVE55 Edge: an environment's value wins over the Global",
         "sample,env,viewenv:Globals,x,newvar,varform:name:g55,varform:value:glob55,addvar,x,viewenv:Staging,x,setvalue:g55=env55,x,"
         "tab:1,seturl:%s/eve55/{{g55}},send%s,dump" % (base, W), lambda h, s: len(rec.hits("/eve55/env55")) == 1),
        ("EVE56 Edge: switching the environment changes where a request goes",
         "sample,env,viewenv:Local,x,setvalue:api=%s/local56,x,viewenv:Staging,x,setvalue:api=%s/staging56,x,useenv:Local,x,tab:1,send%s,dump"
         % (base, base, W), lambda h, s: len(rec.hits("/local56")) == 1 and rec.hits("/staging56") == []),
        ("EVE57 Edge: a new protected environment is listed as protected",
         "sample,env,newenv,envform:name:Prod57,envform:protected:on,createenv,x,dump",
         lambda h, s: "Prod57" in field(s, "quick_look").split("protected=")[-1]),
        ("EVE58 Edge: a renamed environment keeps its values", "sample,env,renameenv:Local,renameto:Dev58,x,useenv:Dev58,x,dump",
         lambda h, s: "Dev58" in envs(s) and "api=http://localhost:8080" in vals(s)),
        ("EVE59 Edge: a secret is shown as dots on the page", "sample,env,x,dump",
         lambda h, s: "token=•••• (secret)" in page(s) and "staging-token-3f1a" not in page(s)),
        ("EVE60 Edge: a typed secret isn't written into the workspace folder", "sample,env,setvalue:token=SECRET-EVE60-xyz,x,x,x,dump",
         lambda h, s: "SECRET-EVE60-xyz" not in C.read_all(everything(os.path.join(h, "workspace")))),
        ("EVE61 Edge: the search finds a variable by its value", "sample,env,envsearch:httpbin,x,dump", lambda h, s: " matches=1 " in page(s)),
        ("EVE62 Edge: Quick look twice is closed again", "sample,quicklook,x,quicklook,x,dump", lambda h, s: field(s, "quick_look").startswith("false")),
        ("EVE63 Edge: a single-quoted .env value keeps its #", dotenv("e63.env", "SQ63='a # b'\n"), lambda h, s: "SQ63=a # b" in vals(s)),
        ("EVE64 Edge: a line of only 'export' is skipped", dotenv("e64.env", "export\nOK64=1\n"),
         lambda h, s: "OK64=1" in vals(s) and '"export"' not in variables(s)),
        ("EVE65 Edge: a GET on a protected environment goes out without asking",
         "sample,useenv:Production,x,tab:1,seturl:%s/eve65,send%s,dump" % (base, W), lambda h, s: len(rec.hits("/eve65")) == 1),
        ("EVE66 Edge: 'Send anyway' on a protected environment sends once",
         "sample,useenv:Production,x,tab:3,seturl:%s/eve66,send,x,sendanyway%s,dump" % (base, W),
         lambda h, s: [g[0] for g in rec.hits("/eve66")] == ["DELETE"]),
        ("EVE67 Edge: two wrong passwords, then the right one, still imports",
         export("sample,env,x,setvalue:api=orig67,x,askexport,exportpassword:right-67,exportto:{out},x,setvalue:api=changed,x,"
                "importdotenv:{out},x,unlockpw:bad-1,x,unlockpw:bad-2,x,unlockpw:right-67,x,dump"), lambda h, s: "api=orig67" in vals(s)),
    ]
    return C.run_cases(tmp, "env4", cases)


# ------------------------------------------------------------------ Capture

def capture_cases(tmp):
    base, _ = C.neg_server()
    mbase, _ = more_server()
    old = "token=staging-token-3f1a"

    def cap(path, rule, host=None, pre="", post=""):
        return "sample,tab:1,%sseturl:%s%s,%s,send%s%s,dump" % (pre, host or base, path, rule, W, post)

    vals = lambda s: field(s, "variables_values")
    variables = lambda s: field(s, "variables")
    v = lambda path, tag: cap("/vals/" + tag, "saverule:api:" + path, mbase)
    cases = [
        ("CPN51 Negative: a path of only dots keeps the old value", cap("/token/c51", "saverule:token:..."), lambda h, s: old in vals(s)),
        ("CPN52 Negative: an index that isn't a number keeps the old value", cap("/token/c52", "saverule:token:data.arr[x]"),
         lambda h, s: old in vals(s)),
        ("CPN53 Negative: an index too large to count keeps the old value", cap("/token/c53", "saverule:token:data.arr[99999999999999999999]"),
         lambda h, s: old in vals(s)),
        ("CPN54 Negative: an index on a text keeps the old value", cap("/token/c54", "saverule:token:data.token[0]"), lambda h, s: old in vals(s)),
        ("CPN55 Negative: a key under a number keeps the old value", cap("/token/c55", "saverule:token:data.n.x"), lambda h, s: old in vals(s)),
        ("CPN56 Negative: null isn't saved as the word null", cap("/token/c56", "saverule:token:data.nil"), lambda h, s: "token=null" not in vals(s)),
        ("CPN57 Negative: a 404 with the right JSON keeps the old value", cap("/status/404?c57", "saverule:token:status"),
         lambda h, s: old in vals(s)),
        ("CPN58 Negative: a header rule on a 500 keeps the old value", cap("/status/500?c58", "saveheader:token:Content-Type"),
         lambda h, s: old in vals(s)),
        ("CPN59 Negative: a rule without a variable makes no nameless variable", cap("/token/c59", "saverule::data.token"),
         lambda h, s: alive(s) and '""' not in variables(s)),
        ("CPN60 Negative: a rule can't make a variable named {{x}}", cap("/token/c60", "saverule:{{x}}:data.token"),
         lambda h, s: alive(s) and "{{x}}" not in variables(s)),
        ("CPN61 Negative: a 302 that isn't followed keeps the old value", cap("/redir/1?c61", "saverule:token:arrived", pre="noredirect,"),
         lambda h, s: old in vals(s)),
        ("CPN62 Negative: a missing key in a 6 MB answer keeps the old value, no hang", cap("/huge/c62", "saverule:token:missing.key"),
         lambda h, s: old in vals(s)),
        ("CPN63 Negative: a bracket that was never opened keeps the old value", cap("/token/c63", "saverule:token:data.arr2]"),
         lambda h, s: old in vals(s)),
        # ---- edge
        ("CPE51 Edge: a header rule reads Content-Type", cap("/token/e51", "saveheader:api:content-type"),
         lambda h, s: "api=application/json" in vals(s)),
        ("CPE52 Edge: a header name in upper case", cap("/token/e52", "saveheader:api:X-REQUEST-ID"), lambda h, s: "api=rid-9" in vals(s)),
        ("CPE53 Edge: a zero is saved as 0, not as nothing", v("zero", "e53"), lambda h, s: '"api=0"' in vals(s)),
        ("CPE54 Edge: false is saved as false", v("f", "e54"), lambda h, s: '"api=false"' in vals(s)),
        ("CPE55 Edge: a 20-digit number keeps every digit", v("big", "e55"), lambda h, s: '"api=12345678901234567890"' in vals(s)),
        ("CPE56 Edge: a negative decimal", v("neg", "e56"), lambda h, s: '"api=-1.5"' in vals(s)),
        ("CPE57 Edge: a text with spaces around it is saved whole", v("s", "e57"), lambda h, s: '"api= spaced "' in vals(s)),
        ("CPE58 Edge: a text with a line break is saved whole", v("nl", "e58"), lambda h, s: '"api=a\\nb"' in vals(s)),
        ("CPE59 Edge: a key with a space in it", v("a b", "e59"), lambda h, s: '"api=spacekey"' in vals(s)),
        ("CPE60 Edge: an item of a list inside an object", v("obj.k[0]", "e60"), lambda h, s: '"api=1"' in vals(s)),
        ("CPE61 Edge: two rules into one variable: the last one wins",
         cap("/token/e61", "saverule:api:data.token,saverule:api:data.n"), lambda h, s: '"api=5"' in vals(s)),
        ("CPE62 Edge: a rule on a gRPC answer", "sample,tab:0,setaddr:{grpc},saverule:api:reply,send,x,x,x,dump",
         lambda h, s: "api=hello Funnel" in vals(s)),
        ("CPE63 Edge: Save to variable from a line of the answer", cap("/token/e63", "x", post=",saveline:2,x,savevarname:tk63,savevar,x"),
         lambda h, s: "tk63" in variables(s) and "tk63=t-1" in vals(s)),
        ("CPE64 Edge: Capture on every send from a line adds the rule", cap("/token/e64", "x", post=",saveevery:2,x"),
         lambda h, s: "data.token" in field(s, "save_rules")),
        ("CPE65 Edge: the same rule run twice makes the variable once",
         cap("/token/e65", "saverule:new65:data.token", post=",send" + W), lambda h, s: variables(s).count('"new65"') == 1),
    ]
    return C.run_cases(tmp, "capture4", cases)


# ------------------------------------------------------------------ Scripts

def script_cases(tmp):
    base, rec = C.neg_server()

    def sc(tag, before=None, after=None, path=None, extra=""):
        def setup(home):
            steps = "sample,tab:1,seturl:%s/%s," % (base, path or tag)
            if before is not None:
                steps += "scriptfile:before:%s," % write(os.path.join(home, "before.js"), before)
            if after is not None:
                steps += "scriptfile:after:%s," % write(os.path.join(home, "after.js"), after)
            return steps + "x,send,x,x,x%s,dump" % extra
        return setup

    con = lambda s: field(s, "console")
    vals = lambda s: field(s, "variables_values")
    variables = lambda s: field(s, "variables")
    headers = lambda tag: [k for g in rec.hits(tag) for k, _ in g[2]]
    test = lambda name, body: "funnel.test('%s', () => { %s });" % (name, body)
    mac = base64.b64encode(hmac.new(b"k", b"d", hashlib.sha256).digest()).decode()
    cases = [
        ("SCN51 Negative: replaceIn leaves a wrong {{$randomInt x}} as typed, no crash",
         sc("scn51", before="console.log('r=' + funnel.variables.replaceIn('{{$randomInt x}}'));"), lambda h, s: "r={{$randomInt x}}" in con(s)),
        ("SCN52 Negative: skipRequest in After is reported, the answer stays", sc("scn52", after="funnel.execution.skipRequest();"),
         lambda h, s: resp(s).startswith("200") and con(s) not in ("", "[]")),
        ("SCN53 Negative: skipRequest in Before sends nothing", sc("scn53", before="funnel.execution.skipRequest();"),
         lambda h, s: alive(s) and rec.hits("/scn53") == []),
        ("SCN54 Negative: After can't change the request that was sent", sc("scn54", after="funnel.request.url = 'http://evil.test/';"),
         lambda h, s: resp(s).startswith("200") and len(rec.hits("/scn54")) == 1),
        ("SCN55 Negative: env.set without a name makes no nameless variable", sc("scn55", before="funnel.env.set('', 'x');"),
         lambda h, s: alive(s) and '""' not in variables(s)),
        ("SCN56 Negative: a script that deletes funnel and console doesn't crash the send",
         sc("scn56", before="globalThis.funnel = null; globalThis.console = null;"), lambda h, s: alive(s)),
        ("SCN57 Negative: a script that breaks its own plumbing (__out) doesn't crash the app",
         sc("scn57", before="globalThis.__out = null; globalThis.__finish = null;"), lambda h, s: alive(s)),
        ("SCN58 Negative: a regular expression that never ends doesn't hang the app",
         sc("scn58", before="/(a+)+$/.test('a'.repeat(40) + '!');", extra=",x,x,x"), lambda h, s: alive(s)),
        ("SCN59 Negative: json() of an empty answer is reported, the answer stays", sc("scn59", after="funnel.response.json();", path="empty200/scn59"),
         lambda h, s: resp(s).startswith("200") and con(s) not in ("", "[]")),
        ("SCN60 Negative: reading a response field that doesn't exist is reported, the answer stays",
         sc("scn60", after="funnel.expect(funnel.response.nope.deeper).to.equal(1);"), lambda h, s: resp(s).startswith("200")),
        ("SCN61 Negative: a test whose promise is rejected is a failed test",
         sc("scn61", after="funnel.test('rej61', () => Promise.reject(new Error('no61')));"),
         lambda h, s: "rej61" in con(s) and "Pass rej61" not in con(s)),
        ("SCN62 Negative: an endless loop in Before is stopped and nothing is sent", sc("scn62", before="while (true) {}", extra=",x,x,x"),
         lambda h, s: alive(s) and rec.hits("/scn62") == []),
        ("SCN63 Negative: a header name with a colon added by a script isn't sent as such",
         sc("scn63", before="funnel.request.headers.add({key: 'X:Bad', value: '1'});"), lambda h, s: "x:bad" not in headers("/scn63")),
        # ---- edge
        ("SCE51 Edge: replaceIn fills {{$randomInt 5 5}} like a send does",
         sc("sce51", before="console.log('r=' + funnel.variables.replaceIn('{{$randomInt 5 5}}'));"), lambda h, s: "r=5" in con(s)),
        ("SCE52 Edge: variables.set is used for this send and not kept",
         sc("sce52", before="funnel.variables.set('v52', 'local52');", path="sce52/{{v52}}"),
         lambda h, s: len(rec.hits("/sce52/local52")) == 1 and "v52" not in variables(s)),
        ("SCE53 Edge: env.set is kept after the send", sc("sce53", before="funnel.env.set('kept53', 'yes');"), lambda h, s: "kept53=yes" in vals(s)),
        ("SCE54 Edge: globals.set is used in the URL of the same send",
         sc("sce54", before="funnel.globals.set('g54', 'gval');", path="sce54/{{g54}}"), lambda h, s: len(rec.hits("/sce54/gval")) == 1),
        ("SCE55 Edge: sha256 of abc", sc("sce55", before="console.log(funnel.crypto.sha256('abc'));"),
         lambda h, s: hashlib.sha256(b"abc").hexdigest() in con(s)),
        ("SCE56 Edge: HMAC-SHA256 in Base64", sc("sce56", before="console.log(funnel.crypto.hmacSha256('k', 'd', 'base64'));"),
         lambda h, s: mac in con(s)),
        ("SCE57 Edge: Base64 there and back with accents and CJK",
         sc("sce57", before="console.log(funnel.crypto.base64Decode(funnel.crypto.base64Encode('héllo 日本')));"), lambda h, s: "héllo 日本" in con(s)),
        ("SCE58 Edge: the response time is a number and the size is above zero",
         sc("sce58", after="console.log(typeof funnel.response.responseTime + ':' + (funnel.response.size > 0));"),
         lambda h, s: "number:true" in con(s)),
        ("SCE59 Edge: a header removed Before isn't sent", sc("sce59", before="funnel.request.headers.remove('X-Client');"),
         lambda h, s: len(rec.hits("/sce59")) == 1 and rec.header("/sce59", "x-client") == []),
        ("SCE60 Edge: upsert replaces a header instead of doubling it",
         sc("sce60", before="funnel.request.headers.upsert({key: 'X-Client', value: 'scripted'});"),
         lambda h, s: rec.header("/sce60", "x-client") == ["scripted"]),
        ("SCE61 Edge: a script can read which environment is active", sc("sce61", before="console.log('env=' + funnel.info.environment);"),
         lambda h, s: "env=Staging" in con(s)),
        ("SCE62 Edge: an async test passes",
         sc("sce62", after="funnel.test('async62', async () => { await Promise.resolve(); funnel.expect(1).to.equal(1); });"),
         lambda h, s: "Pass async62" in con(s)),
        ("SCE63 Edge: expect(...).to.have.keys", sc("sce63", after=test("keys63", "funnel.expect({a: 1, b: 2}).to.have.keys('a', 'b');")),
         lambda h, s: "Pass keys63" in con(s)),
        ("SCE64 Edge: response.to.have.jsonBody with a value", sc("sce64", after=test("jb64", "funnel.response.to.have.jsonBody('ok', true);")),
         lambda h, s: "Pass jb64" in con(s)),
        ("SCE65 Edge: response.to.have.header", sc("sce65", after=test("hd65", "funnel.response.to.have.header('Content-Type');")),
         lambda h, s: "Pass hd65" in con(s)),
        ("SCE66 Edge: a URL changed Before is where the request goes",
         sc("sce66", before="funnel.request.url = funnel.request.url.replace('sce66', 'moved66');"),
         lambda h, s: len(rec.hits("/moved66")) == 1 and rec.hits("/sce66") == []),
    ]
    return C.run_cases(tmp, "scripts4", cases)


# --------------------------------------------------- Save response (examples)

def example_cases(tmp):
    base, _ = C.neg_server()
    mbase, _ = more_server()

    def ex(path, extra="", pre="", host=None, tab=1):
        return "sample,tab:%d,%sseturl:%s%s,send%s,saveexample,x,x%s,dump" % (tab, pre, host or base, path, W, extra)

    def folder(home):
        return os.path.join(home, "workspace", "collections", "examples")

    def orphan(home):
        write(os.path.join(folder(home), "orphan.yaml"), "request: 00000000-0000-0000-0000-000000000000\nname: Orphan\n")
        return "x,dump"

    def junk(home):
        for i in range(500):
            write(os.path.join(folder(home), "junk%d.txt" % i), "junk")
        return "sample,x,dump"

    exs = lambda h: glob.glob(os.path.join(folder(h), "**", "*.yaml"), recursive=True)
    saved = lambda h: C.read_all(exs(h))
    stray = lambda h, word: [p for p in everything(h) if word in os.path.basename(p)
                             and not os.path.abspath(p).startswith(os.path.abspath(folder(h)))]
    listed = lambda s: field(s, "examples").split(" selected_example")[0]
    cases = [
        ("XN51 Negative: an answer with a NUL character is saved or refused, and the next start is fine", ex("/nul/xn51", host=mbase),
         lambda h, s: alive(s) and alive(restart(h))),
        ("XN52 Negative: a PNG answer isn't saved as an example", ex("/png/xn52", host=mbase), lambda h, s: exs(h) == []),
        ("XN53 Negative: an example of a request that doesn't exist is left as it was", orphan,
         lambda h, s: alive(s) and "Orphan" in C.H.read(os.path.join(folder(h), "orphan.yaml"))),
        ("XN54 Negative: 500 stray files in the examples folder don't stop the app", junk, lambda h, s: alive(s) and "Get user" in s),
        ("XN55 Negative: Save as example after the request was deleted saves nothing",
         "sample,tab:1,seturl:%s/xn55,send%s,delete,x,confirm,x,saveexample,x,x,dump" % (base, W), lambda h, s: alive(s) and exs(h) == []),
        ("XN56 Negative: an answer cut short leaves nothing to save", ex("/wrongcl/xn56"), lambda h, s: exs(h) == []),
        ("XN57 Negative: after a send that failed, the answer before it isn't saved as if it were new",
         "sample,tab:1,seturl:%s/xn57,send%s,seturl:http://%s/xn57,send,x,x,x,x,x,saveexample,x,x,dump" % (base, W, CLOSED),
         lambda h, s: exs(h) == []),
        ("XN58 Negative: a request named ../../esc58 saves its example inside the examples folder",
         "sample,tab:1,renamereq:../../esc58,seturl:%s/xn58,send%s,saveexample,x,x,dump" % (base, W),
         lambda h, s: alive(s) and stray(h, "esc58") == []),
        ("XN59 Negative: a request named CON saves its example without a crash",
         "sample,tab:1,renamereq:CON,seturl:%s/xn59,send%s,saveexample,x,x,dump" % (base, W), lambda h, s: alive(s) and len(exs(h)) == 1),
        ("XN60 Negative: a request named ... saves its example without a crash",
         "sample,tab:1,renamereq:...,seturl:%s/xn60,send%s,saveexample,x,x,dump" % (base, W), lambda h, s: alive(s) and len(exs(h)) == 1),
        ("XN61 Negative: an answer with too many headers leaves nothing to save", ex("/manyheaders/xn61"),
         lambda h, s: alive(s) and (exs(h) == [] or resp(s).startswith("200"))),
        ("XN62 Negative: a UTF-16 answer is saved or refused, and the next start is fine", ex("/utf16/xn62", host=mbase),
         lambda h, s: alive(s) and alive(restart(h))),
        # ---- edge
        ("XE51 Edge: an HTML answer is saved", ex("/html/xe51", host=mbase), lambda h, s: "<h1>" in saved(h)),
        ("XE52 Edge: an event stream is saved", ex("/sse/xe52", host=mbase), lambda h, s: "data: 1" in saved(h)),
        ("XE53 Edge: a JSON answer with a byte-order mark is saved", ex("/bomjson/xe53", host=mbase), lambda h, s: "bom" in saved(h)),
        ("XE54 Edge: a deflate answer is saved unpacked", ex("/deflate/xe54", host=mbase), lambda h, s: "df" in saved(h)),
        ("XE55 Edge: gzip inside chunks is saved unpacked", ex("/gzchunk/xe55", host=mbase), lambda h, s: "zc" in saved(h)),
        ("XE56 Edge: an empty 200 is saved", ex("/empty200/xe56"), lambda h, s: len(exs(h)) == 1),
        ("XE57 Edge: a 401 is saved", ex("/basic/xe57", host=mbase), lambda h, s: len(exs(h)) == 1),
        ("XE58 Edge: after redirects, the last answer is the one saved", ex("/redir/2?xe58"), lambda h, s: "arrived" in saved(h)),
        ("XE59 Edge: a saved example is listed after a restart", ex("/xe59", ",x"), lambda h, s: listed(restart(h)) not in ("", "examples=[]", "[]")),
        ("XE60 Edge: examples of two requests don't mix",
         "sample,tab:1,seturl:%s/xe60a,send%s,saveexample,x,x,tab:3,seturl:%s/xe60b,send%s,saveexample,x,x,dump" % (base, W, base, W),
         lambda h, s: len(exs(h)) == 2),
        ("XE61 Edge: a list of 1000 items is saved whole", ex("/items/1000?xe61"), lambda h, s: "999" in saved(h)),
        ("XE62 Edge: text with a tab and line breaks is saved", ex("/text/xe62"), lambda h, s: "line1" in saved(h) and "line2" in saved(h)),
        ("XE63 Edge: Save as example with the response below", ex("/xe63", pre="responsebelow:on,"), lambda h, s: len(exs(h)) == 1),
        ("XE64 Edge: Save as example in a 700x500 window", ex("/xe64", pre="winsize:700:500,"), lambda h, s: len(exs(h)) == 1),
    ]
    return C.run_cases(tmp, "examples4", cases)


# --------------------------------------------------------------------- Tabs

def tab_cases(tmp):
    base, _ = C.neg_server()
    four = "sample,tab:1,tab:2,tab:3,x,"
    huge = "18446744073709551615"
    active = lambda s: field(s, "active")

    def with_other(steps):
        def setup(home):
            seed(home, "other.yaml", collection_yaml("Other", request_yaml("o1")))
            return steps
        return setup

    cases = [
        ("TBN51 Negative: picking the place just past the last tab changes nothing", four + "seltab:4,x,dump",
         lambda h, s: tabs(s) == TABS4 and active(s) == 'Some("Logout")'),
        ("TBN52 Negative: Reopen after Close all and a restart is harmless", four + "closeall,x,x,x",
         lambda h, s: alive(restart(h, "reopentab,x,dump"))),
        ("TBN53 Negative: a double-click where a tab would be, with none open", "sample,closeall,x,dbltab,x,dump",
         lambda h, s: alive(s) and tabs(s) == []),
        ("TBN54 Negative: Close ten times with four tabs open", four + ",".join(["key:cmd+W"] * 10) + ",x,dump",
         lambda h, s: alive(s) and tabs(s) == []),
        ("TBN55 Negative: picking a tab number too large to count", four + "seltab:%s,x,dump" % huge,
         lambda h, s: tabs(s) == TABS4 and active(s) == 'Some("Logout")'),
        ("TBN56 Negative: moving a tab from a place too large to count", four + "movetab:%s:0,x,dump" % huge,
         lambda h, s: sorted(tabs(s)) == sorted(TABS4)),
        ("TBN57 Negative: moving a tab to a place too large to count", four + "movetab:0:%s,x,dump" % huge,
         lambda h, s: sorted(tabs(s)) == sorted(TABS4)),
        ("TBN58 Negative: dragging a tab from a place too large to count", four + "dragtab:%s:0,x,dump" % huge,
         lambda h, s: sorted(tabs(s)) == sorted(TABS4)),
        ("TBN59 Negative: deleting the collection closes its tabs", four + "deletecol:Shop Backend,x,confirm,x,dump",
         lambda h, s: alive(s) and tabs(s) == []),
        ("TBN60 Negative: Undo after that brings the collection back", four + "deletecol:Shop Backend,x,confirm,x,undo,x,x,dump",
         lambda h, s: "Get user" in names(s, "Shop Backend")),
        ("TBN61 Negative: Reopen closed tab after its collection was deleted opens nothing",
         four + "key:cmd+W,x,deletecol:Shop Backend,x,confirm,x,reopentab,x,dump", lambda h, s: alive(s) and tabs(s) == []),
        ("TBN62 Negative: closing a tab while its request is on its way is harmless",
         "sample,tab:1,seturl:%s/delay/3,send,key:cmd+W,x,x,x,x,dump" % base, lambda h, s: alive(s) and "Get user" not in tabs(s)),
        ("TBN63 Negative: Close all while a request is on its way is harmless",
         "sample,tab:1,seturl:%s/delay/3,send,closeall,x,x,x,x,dump" % base, lambda h, s: alive(s) and tabs(s) == []),
        # ---- edge
        ("TBE51 Edge: three new requests open three more tabs", "sample,new,x,new,x,new,x,dump", lambda h, s: len(tabs(s)) == 4),
        ("TBE52 Edge: two tabs closed and one reopened leaves one to reopen", four + "key:cmd+W,x,key:cmd+W,x,reopentab,x,dump",
         lambda h, s: "closed_tabs=1" in s and len(tabs(s)) == 3),
        ("TBE53 Edge: Reopen brings back the tab closed last", four + "key:cmd+W,x,key:cmd+W,x,reopentab,x,dump",
         lambda h, s: set(tabs(s)) == {"SayHello", "Get user", "Create session"}),
        ("TBE54 Edge: a WebSocket tab and a gRPC tab come back, the active one too", "sample,tab:4,x,tab:0,x,x,x",
         lambda h, s: (lambda again: "Echo feed" in tabs(again) and active(again) == 'Some("SayHello")')(restart(h))),
        ("TBE55 Edge: a tab moved right and back is where it was", four + "movetab:1:2,x,movetab:2:1,x,dump", lambda h, s: tabs(s) == TABS4),
        ("TBE56 Edge: picking the first tab makes it the active one", four + "seltab:0,x,dump", lambda h, s: active(s) == 'Some("SayHello")'),
        ("TBE57 Edge: renaming the request renames its tab", four + "renamereq:Renamed57,x,dump",
         lambda h, s: tabs(s) == ["SayHello", "Get user", "Create session", "Renamed57"]),
        ("TBE58 Edge: a 500-character tab name leaves the active tab in view", four + "winsize:1024:640,renamereq:%s,x,x,dump" % ("n" * 500),
         lambda h, s: "active_tab_visible=true" in s),
        ("TBE59 Edge: a real drag of the first tab to the end", four + "dragtab:0:3,x,x,dump", lambda h, s: tabs(s)[-1:] == ["SayHello"]),
        ("TBE60 Edge: closing the active tab in the middle makes a neighbour active", four + "seltab:1,x,key:cmd+W,x,dump",
         lambda h, s: len(tabs(s)) == 3 and active(s) in ('Some("SayHello")', 'Some("Create session")')),
        ("TBE61 Edge: Reopen tabs switched off and on again still brings them back", four + "reopentabs:off,x,reopentabs:on,x,x,x",
         lambda h, s: len(tabs(restart(h))) == 4),
        ("TBE62 Edge: an edit is still there after the tab is closed and reopened",
         "sample,tab:1,seturl:http://edited62.test/x,x,x,key:cmd+W,x,reopentab,x,dump", lambda h, s: "edited62.test" in field(s, "req")),
        ("TBE63 Edge: the tab of a request moved to another collection stays open",
         with_other("sample,palette,x,typetext:Get user,x,key:Enter,x,moveto:Get user:Other,x,x,dump"),
         lambda h, s: "Get user" in tabs(s) and "Get user" in names(s, "Other")),
        ("TBE64 Edge: twenty new requests, the active tab in view", "sample," + "new," * 20 + "x,x,dump",
         lambda h, s: len(tabs(s)) == 21 and "active_tab_visible=true" in s),
    ]
    return C.run_cases(tmp, "tabs4", cases)


# ------------------------------------------------------------------ History

def history_cases(tmp):
    base, _ = C.neg_server()

    def entry(i, extra=None, minutes=None):
        now = datetime.datetime.now(datetime.timezone.utc)
        at = now - datetime.timedelta(minutes=600 - i if minutes is None else minutes)
        e = {"id": str(uuid.uuid4()), "at": at.strftime("%Y-%m-%dT%H:%M:%SZ"), "name": "req %d" % i, "protocol": "Http",
             "badge": "GET", "sent": {"target": "GET %s/h%d" % (base, i), "headers": [], "body": ""},
             "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}
        e.update(extra or {})
        return json.dumps(e, ensure_ascii=False)

    def seeded(text, steps="history,x,dump", mode="w"):
        def setup(home):
            write(os.path.join(home, "history.jsonl"), text, mode)
            return steps
        return setup

    def as_folder(home):
        os.makedirs(os.path.join(home, "history.jsonl"), exist_ok=True)
        return "sample,tab:1,seturl:%s/hn57,send%s,history,x,dump" % (base, W)

    def typed(name, headers, path):
        def setup(home):
            p = write(os.path.join(home, name), json.dumps(headers))
            return "sample,tab:1,seturl:%s%s,kvjson:on,kvjsonfile:%s,x,send%s,dump" % (base, path, p, W)
        return setup

    def body(name, text, path):
        def setup(home):
            return "sample,tab:2,seturl:%s%s,setmsgfile:%s,x,send%s,dump" % (base, path, write(os.path.join(home, name), text), W)
        return setup

    count = lambda s: int((field(s, "history").split() or ["0"])[0])
    log = lambda h: C.read_all([os.path.join(h, "history.jsonl")])
    send = "sample,tab:1,seturl:%s%s,send" + W + ","
    good = entry(9) + "\n"
    three = "".join(entry(i) + "\n" for i in range(3))
    with_one_bad = lambda extra: seeded(entry(1, extra) + "\n" + good)
    cases = [
        ("HN51 Negative: an entry whose id isn't an id keeps the others", with_one_bad({"id": "nope"}), lambda h, s: count(s) >= 1),
        ("HN52 Negative: an entry dated 'yesterday' keeps the others", with_one_bad({"at": "yesterday"}), lambda h, s: count(s) >= 1),
        ("HN53 Negative: an entry with an outcome Funnel doesn't know keeps the others", with_one_bad({"outcome": {"Exploded": 1}}),
         lambda h, s: count(s) >= 1),
        ("HN54 Negative: a duration written as a word keeps the others", with_one_bad({"duration_ms": "fast"}), lambda h, s: count(s) >= 1),
        ("HN55 Negative: an entry that sent nothing (null) keeps the others", with_one_bad({"sent": None}), lambda h, s: count(s) >= 1),
        ("HN56 Negative: the same id on two entries doesn't crash", seeded(good + good), lambda h, s: count(s) in (1, 2)),
        ("HN57 Negative: a folder where the History file should be doesn't stop a send", as_folder, lambda h, s: resp(s).startswith("200")),
        ("HN58 Negative: Resend of an entry whose request is gone says so", seeded(good, "history,x,resend,x,dump"),
         lambda h, s: alive(s) and "no longer exists" in toasts(s)),
        ("HN59 Negative: an entry dated in the year 9999 doesn't break the list", seeded(entry(1, {"at": "9999-12-31T23:59:59Z"}) + "\n"),
         lambda h, s: alive(s) and count(s) <= 1),
        ("HN60 Negative: an entry dated in the year 1 doesn't break the list", seeded(entry(1, {"at": "0001-01-01T00:00:00Z"}) + "\n"),
         lambda h, s: alive(s) and count(s) <= 1),
        ("HN61 Negative: an entry with a 5 MB body doesn't hang the list",
         seeded(entry(1, {"sent": {"target": "GET http://x.test/", "headers": [], "body": "b" * 5000000}}) + "\n"), lambda h, s: alive(s)),
        ("HN62 Negative: keeping History for 0 days in settings doesn't crash",
         lambda home: (write(os.path.join(home, "settings.json"), json.dumps({"history_days": 0})), seeded(three)(home))[1],
         lambda h, s: alive(s)),
        ("HN63 Negative: a Private-Token header isn't kept in History", typed("hn63.json", {"Private-Token": "glpat-hn63-secret"}, "/hn63"),
         lambda h, s: count(s) == 1 and "glpat-hn63-secret" not in log(h) and "glpat-hn63-secret" not in field(s, "history_sent")),
        ("HN64 Negative: an X-Amz-Security-Token header isn't kept in History",
         typed("hn64.json", {"X-Amz-Security-Token": "amz-hn64-secret"}, "/hn64"),
         lambda h, s: count(s) == 1 and "amz-hn64-secret" not in log(h)),
        ("HN65 Negative: an access_token in the query isn't kept in History", send % (base, "/hn65?access_token=qs-hn65-secret&page=2") + "dump",
         lambda h, s: count(s) == 1 and "qs-hn65-secret" not in log(h) and "page=2" in log(h)),
        ("HN66 Negative: a refresh_token in a JSON body isn't kept in History", body("hn66.json", '{"refresh_token": "rt-hn66-secret", "n": 1}', "/hn66"),
         lambda h, s: count(s) == 1 and "rt-hn66-secret" not in log(h)),
        # ---- edge
        ("HE51 Edge: a GET, a POST and a DELETE are three entries",
         "sample,tab:1,seturl:%s/he51a,send%s,tab:2,seturl:%s/he51b,send%s,tab:3,seturl:%s/he51c,send%s,dump" % (base, W, base, W, base, W),
         lambda h, s: count(s) == 3),
        ("HE52 Edge: a 404 is listed", send % (base, "/status/404?he52") + "dump", lambda h, s: count(s) == 1),
        ("HE53 Edge: an entry is still there after a restart", send % (base, "/he53") + "x", lambda h, s: count(restart(h)) == 1),
        ("HE54 Edge: a cleared History is still empty after a restart", send % (base, "/he54") + "clearhistory,x,x",
         lambda h, s: count(restart(h)) == 0),
        ("HE55 Edge: Clear, then Undo, brings the entries back", seeded(three, "history,x,clearhistory,x,undo,x,dump"),
         lambda h, s: count(s) == 3 and len(log(h).splitlines()) == 3),
        ("HE64 Edge: Undo of a Clear keeps what was sent after it",
         seeded(three, "sample,history,x,clearhistory,x,tab:1,seturl:%s/he64,send,x,x,x,undo,x,dump" % base), lambda h, s: count(s) == 4),
        ("HE56 Edge: a made-up number is kept as the number that was sent",
         send % (base, "/he56/{{$randomInt 7 7}}") + "dump", lambda h, s: "/he56/7" in log(h)),
        ("HE57 Edge: 200 entries are all listed", seeded("".join(entry(i) + "\n" for i in range(200))), lambda h, s: count(s) == 200),
        ("HE58 Edge: an entry with an emoji name and an Arabic path", seeded(entry(1, {"name": "طلب 🚀"}) + "\n"), lambda h, s: count(s) == 1),
        ("HE59 Edge: a redirect that was followed is one entry", send % (base, "/redir/3?he59") + "dump", lambda h, s: count(s) == 1),
        ("HE60 Edge: a send with redirects off is one entry", "sample,tab:1,noredirect,seturl:%s/redir/1?he60,send%s,dump" % (base, W),
         lambda h, s: count(s) == 1),
        ("HE61 Edge: History in a 700x500 window", seeded(three, "winsize:700:500,history,x,x,dump"), lambda h, s: count(s) == 3),
        ("HE62 Edge: an entry with no duration loads", seeded(entry(1, {"duration_ms": None}) + "\n" + good), lambda h, s: count(s) >= 1),
        ("HE63 Edge: a History file that ends without a line break", seeded(entry(1) + "\n" + entry(2)), lambda h, s: count(s) == 2),
    ]
    return C.run_cases(tmp, "history4", cases)


GROUPS = [
    ("ne4_collections", ("collections", "tree", "ne4", "negative", "edge"), collection_cases),
    ("ne4_env", ("env", "environments", "ne4", "negative", "edge"), env_cases),
    ("ne4_capture", ("capture", "ne4", "negative", "edge"), capture_cases),
    ("ne4_scripts", ("scripts", "script", "ne4", "negative", "edge"), script_cases),
    ("ne4_examples", ("examples", "example", "saveresponse", "ne4", "negative", "edge"), example_cases),
    ("ne4_tabs", ("tabs", "tab", "ne4", "negative", "edge"), tab_cases),
    ("ne4_history", ("history", "ne4", "negative", "edge"), history_cases),
]
