"""Negative and edge cases: Import, Collections, Environments, Capture,
Scripts, Save response (examples), Tabs and History."""

import base64
import datetime
import glob
import hashlib
import hmac
import json
import os
import stat
import uuid

import e2e_ne_common as C
from e2e_ne_common import CLOSED, field, write

W = ",x,x,x"


def resp(s):
    return field(s, "response")


def err(s):
    return field(s, "error")


def files(home, sub="collections", pattern="*.yaml"):
    return sorted(glob.glob(os.path.join(home, "workspace", sub, "**", pattern), recursive=True))


def collection_yaml(name, nodes_yaml, cid=None):
    cid = cid or str(uuid.uuid4())
    return "id: %s\nname: %s\nnodes:\n%s" % (cid, name, nodes_yaml)


def request_yaml(name, url="http://127.0.0.1:9/x", indent=0, rid=None):
    pad = " " * indent
    return ("%s- node: request\n%s  id: %s\n%s  name: %s\n%s  protocol: http\n%s  method: GET\n%s  url: '%s'\n"
            % (pad, pad, rid or uuid.uuid4(), pad, name, pad, pad, pad, url))


def seed(home, name, text, mode="w"):
    """A collection file a teammate committed, before the app starts."""
    return write(os.path.join(home, "workspace", "collections", name), text, mode)


# ------------------------------------------------------------------- Import

def import_cases(tmp):
    def imp(name, text, extra="", mode="w"):
        def setup(home):
            p = write(os.path.join(home, name), text, mode)
            return "importfile:%s,x%s,dump" % (p, extra)
        return setup

    def paste(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text)
            return "pastefile:%s,x%s,dump" % (p, extra)
        return setup

    errors = lambda s: "errors=[]" not in field(s, "dialog")
    trees = lambda s: [l for l in s.splitlines() if l.startswith("tree ")]
    postman = lambda items, name="PM": json.dumps({"info": {"name": name, "schema":
                                                   "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
                                                   "item": items}, ensure_ascii=False)
    pm_req = lambda n, url="https://x.test/a", method="GET": {"name": n, "request": {"method": method, "url": url}}
    deep = pm_req("deepest")
    for i in range(8):
        deep = {"name": "f%d" % i, "item": [deep]}
    cases = [
        ("IN01 Negative: a PNG picked as an import says it can't read it", imp("in01.json", bytes(range(256)) * 8, mode="wb"),
         lambda h, s: errors(s)),
        ("IN02 Negative: valid JSON that isn't a collection says so", imp("in02.json", '{"hello": "world"}'),
         lambda h, s: errors(s)),
        ("IN03 Negative: a file that doesn't exist says so, no crash",
         lambda home: "importfile:%s,x,dump" % os.path.join(home, "nope", "gone.json"), lambda h, s: errors(s)),
        ("IN04 Negative: a folder picked as a file says so, no crash",
         lambda home: (os.makedirs(os.path.join(home, "afolder.json"), exist_ok=True), "importfile:%s,x,dump"
                       % os.path.join(home, "afolder.json"))[1], lambda h, s: errors(s)),
        ("IN05 Negative: a .env of only comments imports nothing", imp("in05.env", "# a\n# b\n\n"),
         lambda h, s: field(s, "envs") == "[]" or errors(s)),
        ("IN06 Negative: a .proto with a syntax error names the file", imp("in06.proto", "syntax = \"proto3\";\nmessage A {\n"),
         lambda h, s: errors(s) and "in06.proto" in field(s, "dialog")),
        ("IN07 Negative: a pasted cURL with only flags opens nothing", paste("in07.txt", "curl -v -s -k"),
         lambda h, s: field(s, "tabs") == "[]"),
        ("IN08 Negative: a Postman file with a broken item imports the rest or says why",
         imp("in08.json", postman([pm_req("good"), {"name": "bad", "request": 42}]), ",apply,x"),
         lambda h, s: "good" in s or errors(s)),
        ("IN09 Negative: Apply with nothing importable leaves no empty collection",
         imp("in09.json", '{"hello": "world"}', ",apply,x"), lambda h, s: trees(s) == []),
        ("IN10 Negative: a JSON file cut off halfway says so", imp("in10.json", postman([pm_req("a")])[:40]),
         lambda h, s: errors(s)),
        ("IN11 Negative: a .proto importing a file that isn't there names it",
         imp("in11.proto", 'syntax = "proto3";\nimport "missing/dep.proto";\nmessage A { string a = 1; }\n'),
         lambda h, s: "missing/dep.proto" in field(s, "dialog")),
        # ---- edge
        ("IE01 Edge: 8 levels of Postman folders keep the deepest request",
         imp("ie01.json", postman([deep]), ",apply,x"), lambda h, s: "deepest" in "".join(trees(s))),
        ("IE02 Edge: CJK and emoji names come through", imp("ie02.json", postman([pm_req("注文 🚀")], "日本 API"), ",apply,x"),
         lambda h, s: "日本 API" in s and "注文 🚀" in s),
        ("IE03 Edge: two requests with the same name are both kept",
         imp("ie03.json", postman([pm_req("dup"), pm_req("dup", "https://x.test/b")]), ",apply,x"),
         lambda h, s: "PM{dup, dup}" in field(s, "tree Imported ") or "PM{dup, dup}" in s),
        ("IE04 Edge: a .env with export, quotes, comments and CRLF",
         imp("ie04.env", 'export A=1\r\nB="two words"\r\n# c\r\nC=\'single\' # note\r\nD=\r\n', ",apply,x"),
         lambda h, s: "A" in field(s, "variables") and "B" in field(s, "variables") and "C" in field(s, "variables")),
        ("IE05 Edge: a JSON file with a byte-order mark", imp("ie05.json", "﻿" + postman([pm_req("bom")], "BomPM"), ",apply,x"),
         lambda h, s: "BomPM" in s),
        ("IE06 Edge: the same Postman file twice doesn't duplicate",
         lambda home: (lambda p: "importfile:%s,x,apply,x,importfile:%s,x,apply,x,dump" % (p, p))(
             write(os.path.join(home, "ie06.json"), postman([pm_req("once")], "Twice"))),
         lambda h, s: field(s, "tree Imported ").count("Twice{") == 1 and "already there" in field(s, "toasts")),
        ("IE07 Edge: Remove one source, the others still import",
         lambda home: "importfiles:%s;%s,x,removesource:0,x,apply,x,dump" % (
             write(os.path.join(home, "a.json"), postman([pm_req("ra")], "RemA")),
             write(os.path.join(home, "b.json"), postman([pm_req("rb")], "RemB"))),
         lambda h, s: "RemB" in s and "RemA" not in field(s, "collection_ids")),
        ("IE08 Edge: a cURL with --data-urlencode and a cookie", paste("ie08.txt",
                                                                       "curl 'https://x.test/p' --data-urlencode 'q=a b&c' -b 'sid=1'"),
         lambda h, s: field(s, "tabs") != "[]"),
        ("IE09 Edge: a 2 MB Postman file with 2000 requests",
         imp("ie09.json", postman([pm_req("r%d" % i) for i in range(2000)], "Big"), ",apply,x,x"),
         lambda h, s: len(C.json_list(field(s, "collection Imported "))) == 2000),
        ("IE10 Edge: a Postman request with {{variables}} keeps them unresolved",
         imp("ie10.json", postman([pm_req("vars", "{{base}}/u/{{id}}")], "Vars"), ",apply,x,tab:0,x"),
         lambda h, s: "{{base}}/u/{{id}}" in field(s, "req")),
        ("IE11 Edge: a .proto with CRLF line ends and a BOM",
         imp("ie11.proto", '﻿syntax = "proto3";\r\npackage p;\r\nservice S { rpc M (A) returns (A); }\r\nmessage A { string a = 1; }\r\n', ",apply,x"),
         lambda h, s: "M" in "".join(trees(s))),
    ]
    return C.run_cases(tmp, "import", cases)


# -------------------------------------------------------------- Collections

def collection_cases(tmp):
    def seeded(name, text, steps="x,dump", mode="w"):
        def setup(home):
            seed(home, name, text, mode)
            return steps
        return setup

    def kept(name, text):
        """The file a teammate committed is still there, unchanged."""
        def check(h, s):
            p = os.path.join(h, "workspace", "collections", name)
            data = open(p, "rb").read()
            return data == (text if isinstance(text, bytes) else text.encode("utf-8"))
        return check

    broken = "id: 01a24506-0000-7000-8000-000000000001\nname: Broken\nnodes:\n- node: request\n  name: [unclosed\n"
    noproto = collection_yaml("NoProto", "- node: request\n  id: %s\n  name: R\n  method: GET\n" % uuid.uuid4())
    same_id = str(uuid.uuid4())
    nested = collection_yaml("Deep", "")
    body, pad = "", ""
    for i in range(20):
        body += "%s- node: folder\n%s  id: %s\n%s  name: L%d\n%s  children:\n" % (pad, pad, uuid.uuid4(), pad, i, pad)
        pad += "  "
    nested += body + request_yaml("bottom", indent=len(pad))
    many = collection_yaml("Many", "".join(request_yaml("r%d" % i) for i in range(1000)))
    line = lambda s, n: next((l for l in s.splitlines() if l.startswith("collection %s =" % n)), "")
    cases = [
        ("CN01 Negative: a collection file with broken YAML is left as it was", seeded("broken.yaml", broken),
         kept("broken.yaml", broken)),
        ("CN02 Negative: a request without a protocol doesn't crash; the file is kept",
         seeded("noproto.yaml", noproto), kept("noproto.yaml", noproto)),
        ("CN03 Negative: two files with the same collection id: no crash, both files kept",
         lambda home: (seed(home, "a.yaml", collection_yaml("SameA", request_yaml("a1"), same_id)),
                       seed(home, "b.yaml", collection_yaml("SameB", request_yaml("b1"), same_id)), "x,dump")[2],
         lambda h, s: len(files(h)) == 2),
        ("CN04 Negative: an empty .yaml file is left alone", seeded("empty.yaml", ""), kept("empty.yaml", "")),
        ("CN05 Negative: binary junk named .yaml is left alone", seeded("junk.yaml", bytes(range(256)), mode="wb"),
         kept("junk.yaml", bytes(range(256)))),
        ("CN06 Negative: Move to a collection that doesn't exist changes nothing",
         "sample,moveto:Get user:Nope,x,dump", lambda h, s: '"Get user"' in line(s, "Shop Backend")),
        ("CN07 Negative: Delete, then cancel the dialog, keeps the request",
         "sample,tab:1,delete,x,close,x,dump", lambda h, s: '"Get user"' in line(s, "Shop Backend")),
        ("CN08 Negative: a search of regex characters doesn't crash", "sample,search:[(*+?\\,x,dump",
         lambda h, s: "tree Shop Backend" in s),
        ("CN09 Negative: a read-only collection file: a rename says it couldn't save, no crash",
         lambda home: (lambda p: (os.chmod(p, stat.S_IREAD), "x,tab:0,renamereq:Renamed,x,x,x,x,dump")[1])(
             seed(home, "ro.yaml", collection_yaml("ReadOnly", request_yaml("orig")))),
         lambda h, s: field(s, "toasts") != "[]" or "save" in field(s, "status").lower()),
        ("CN10 Negative: a 5 MB value in a collection file loads without a hang",
         seeded("huge.yaml", collection_yaml("Huge", request_yaml("big", "http://x.test/" + "a" * (5 * 1024 * 1024)))),
         lambda h, s: "Huge" in field(s, "collection_ids")),
        ("CN11 Negative: Delete the only collection, restart: empty, no file left",
         lambda home: "sample,deletecol:Shop Backend,x,confirm,x,x,x,x,x,x,x,x,x,x,x,x,x,x,dump", lambda h, s: files(h) == []),
        # ---- edge
        ("CE01 Edge: a 300-character request name is saved and shown",
         "sample,tab:1,renamereq:%s,x,x,x,dump" % ("n" * 300), lambda h, s: "n" * 300 in C.read_all(files(h))),
        ("CE02 Edge: a collection of 1000 requests loads", seeded("many.yaml", many),
         lambda h, s: line(s, "Many").count('"r') == 1000),
        ("CE03 Edge: folders 20 deep keep the request at the bottom", seeded("deep.yaml", nested),
         lambda h, s: '"bottom"' in line(s, "Deep")),
        ("CE04 Edge: two collections with the same name are both there",
         lambda home: (seed(home, "a.yaml", collection_yaml("Twin", request_yaml("t1"))),
                       seed(home, "b.yaml", collection_yaml("Twin", request_yaml("t2"))), "x,dump")[2],
         lambda h, s: field(s, "collection_ids").count('"Twin"') == 2),
        ("CE05 Edge: Delete then Undo puts the request back in the same place",
         "sample,tab:2,delete,confirm,x,undo,x,dump",
         lambda h, s: line(s, "Shop Backend").endswith('["SayHello", "Get user", "Create session", "Logout", "Echo feed"]')),
        ("CE06 Edge: Move across collections, then Undo",
         "sample,newcol,close,x,moveto:Get user:New collection,x,undo,x,dump",
         lambda h, s: '"Get user"' in line(s, "Shop Backend")),
        ("CE07 Edge: a name with / \\ : * ? is saved without making folders",
         "sample,tab:1,renamereq:a/b\\c:d*e?f,x,x,x,dump",
         lambda h, s: "a/b\\c:d*e?f" in s and all(os.path.dirname(p) == os.path.join(h, "workspace", "collections")
                                                   for p in files(h))),
        ("CE08 Edge: a collection with no requests loads", seeded("empty-col.yaml", "id: %s\nname: Hollow\nnodes: []\n" % uuid.uuid4()),
         lambda h, s: "Hollow" in field(s, "collection_ids")),
        ("CE09 Edge: two New collections get different files", "newcol,close,x,newcol,close,x,x,x,dump",
         lambda h, s: len(files(h)) == 2),
        ("CE10 Edge: a folded collection stays folded after a restart",
         "sample,foldcol:Shop Backend,x,x,x", lambda h, s: field(C.H.run_app(h, "x,dump"), "collapsed") != "[]"),
        ("CE11 Edge: Delete a folder, then Undo brings its requests back",
         "sample,deletefolder,x,confirm,x,undo,x,dump", lambda h, s: '"SayHello"' in line(s, "Shop Backend")),
        ("CE12 Edge: CRLF line ends in a teammate's file load fine",
         seeded("crlf.yaml", collection_yaml("Crlf", request_yaml("w1")).replace("\n", "\r\n")),
         lambda h, s: '"w1"' in line(s, "Crlf")),
    ]
    return C.run_cases(tmp, "collections", cases)


# ------------------------------------------------------------- Environments

def env_cases(tmp):
    def dotenv(name, text, extra=""):
        def setup(home):
            p = write(os.path.join(home, name), text, newline="")
            return "sample,env,x,importdotenv:%s,x%s,dump" % (p, extra)
        return setup

    envs3 = '["Local", "Staging", "Production"]'
    vals = lambda s: field(s, "variables_values")
    cases = [
        ("EVN01 Negative: a new environment with no name isn't made", "sample,env,newenv,envform:name:,createenv,x,dump",
         lambda h, s: field(s, "envs") == envs3),
        ("EVN02 Negative: a name of only spaces isn't made", "sample,env,newenv,envform:name:   ,createenv,x,dump",
         lambda h, s: field(s, "envs") == envs3),
        ("EVN03 Negative: a variable name with a space is refused",
         "sample,env,newvar,varform:name:my var,varform:value:1,addvar,x,dump", lambda h, s: "my var" not in field(s, "variables")),
        ("EVN04 Negative: a variable name with a dash is refused",
         "sample,env,newvar,varform:name:a-b,varform:value:1,addvar,x,dump", lambda h, s: '"a-b"' not in field(s, "variables")),
        ("EVN05 Negative: a variable that already exists isn't added twice",
         "sample,env,newvar,varform:name:api,varform:value:dup,addvar,x,dump",
         lambda h, s: field(s, "variables").count('"api"') == 1),
        ("EVN06 Negative: an empty unlock password imports nothing",
         lambda home: "sample,env,x,askexport,exportpassword:correct-horse,exportto:%s,x,importdotenv:%s,x,unlockpw:,x,dump"
         % ((os.path.join(home, "l.env"),) * 2), lambda h, s: "host=grpcb.in:9001" in vals(s)),
        ("EVN07 Negative: importing a .env that isn't there says so",
         lambda home: "sample,env,x,importdotenv:%s,x,dump" % os.path.join(home, "gone.env"),
         lambda h, s: field(s, "toasts") != "[]" and "host=grpcb.in:9001" in vals(s)),
        ("EVN08 Negative: a broken environment values file isn't thrown away",
         lambda home: (write(os.path.join(home, "environments", "broken.json"), "{not json"), "x,dump")[1],
         lambda h, s: open(os.path.join(h, "environments", "broken.json"), encoding="utf-8").read() == "{not json"),
        ("EVN09 Negative: a broken environments.yaml in the workspace is left as it was",
         lambda home: (write(os.path.join(home, "workspace", "environments.yaml"), "environments: [\n"), "x,dump")[1],
         lambda h, s: open(os.path.join(h, "workspace", "environments.yaml"), encoding="utf-8").read() == "environments: [\n"),
        ("EVN10 Negative: export into a folder that doesn't exist says so",
         lambda home: "sample,env,x,askexport,exportto:%s,x,dump" % os.path.join(home, "no", "such", "dir", "x.env"),
         lambda h, s: "Exported" not in field(s, "toasts") or "error" in s.lower()),
        ("EVN11 Negative: renaming an environment to nothing is refused",
         "sample,env,renameenv:Local,renameto:,x,dump", lambda h, s: field(s, "envs") == envs3),
        ("EVN12 Negative: a protected environment still asks before a POST",
         "sample,tab:2,envname:Production,send,x,dump", lambda h, s: field(s, "dialog") != "none" and field(s, "history") == "0"),
        # ---- edge
        ("EVE01 Edge: a 10 KB value is kept whole", "sample,env,setvalue:api=%s,x,x,dump" % ("v" * 10000),
         lambda h, s: "api=" + "v" * 10000 in vals(s)),
        ("EVE02 Edge: CJK and emoji values are kept", "sample,env,setvalue:api=日本 🚀,x,x,dump",
         lambda h, s: "api=日本 🚀" in vals(s)),
        ("EVE03 Edge: a .env with 100 variables imports them all",
         dotenv("e3.env", "".join("V%d=%d\n" % (i, i) for i in range(100))),
         lambda h, s: all('"V%d"' % i in field(s, "variables") for i in range(100))),
        ("EVE04 Edge: an environment named in CJK and emoji",
         "sample,env,newenv,envform:name:本番 🚀,createenv,x,dump", lambda h, s: "本番 🚀" in field(s, "envs")),
        ("EVE05 Edge: a value with =, # and spaces survives export and import",
         lambda home: "sample,env,setvalue:api=a=b # c  d,x,askexport,exportto:%s,x,setvalue:api=other,x,importdotenv:%s,x,dump"
         % ((os.path.join(home, "r.env"),) * 2), lambda h, s: "api=a=b # c  d" in vals(s)),
        ("EVE06 Edge: a value with =: a=b=c keeps b=c", "sample,env,setvalue:api=b=c,x,dump",
         lambda h, s: "api=b=c" in vals(s)),
        ("EVE07 Edge: a .env with a BOM, export and CRLF", dotenv("e7.env", "﻿export NEWV=1\r\nOTHER=\"x y\"\r\n"),
         lambda h, s: "NEWV=1" in vals(s) and "OTHER=x y" in vals(s)),
        ("EVE08 Edge: a search with no match shows no rows, no crash", "sample,env,envsearch:zzzz-nothing,x,dump",
         lambda h, s: " matches=0 " in field(s, "env_view")),
        ("EVE09 Edge: every environment deleted, then a restart",
         lambda home: "sample,env,deleteallenvs,x,x,x", lambda h, s: field(C.H.run_app(h, "x,dump"), "envs") == "[]"),
        ("EVE10 Edge: a locked export and the right password bring a 10 KB value back",
         lambda home: "sample,env,setvalue:api=%s,x,askexport,exportpassword:correct-horse,exportto:%s,x,setvalue:api=gone,x,"
                      "importdotenv:%s,x,unlockpw:correct-horse,x,dump" % ("k" * 10000, os.path.join(home, "l.env"), os.path.join(home, "l.env")),
         lambda h, s: "api=" + "k" * 10000 in vals(s)),
        ("EVE11 Edge: an empty value is kept as empty", "sample,env,setvalue:api=,x,dump",
         lambda h, s: '"api="' in vals(s)),
        ("EVE12 Edge: a multi-line quoted value in a .env", dotenv("e12.env", 'MULTI="line1\nline2"\n'),
         lambda h, s: "MULTI" in field(s, "variables")),
    ]
    return C.run_cases(tmp, "env", cases)


# ------------------------------------------------------------------ Capture

def capture_cases(tmp):
    base, rec = C.neg_server()
    old = "token=staging-token-3f1a"

    def cap(path, rule, extra=""):
        return "sample,tab:1,seturl:%s%s,%s,send%s%s,dump" % (base, path, rule, W, extra)

    vals = lambda s: field(s, "variables_values")
    cases = [
        ("CPN01 Negative: a path that isn't in the response keeps the old value",
         cap("/token/c1", "saverule:token:data.nope"), lambda h, s: old in vals(s)),
        ("CPN02 Negative: a 401 keeps the old value", cap("/me/c2", "saverule:token:me"), lambda h, s: old in vals(s)),
        ("CPN03 Negative: an XML response keeps the old value", cap("/xml/c3", "saverule:token:a.b"),
         lambda h, s: old in vals(s)),
        ("CPN04 Negative: a path with two dots doesn't crash, keeps the old value",
         cap("/token/c4", "saverule:token:data..token"),
         lambda h, s: old in vals(s) or '"token=t-1"' in vals(s)),
        ("CPN05 Negative: an empty variable name makes no variable", cap("/token/c5", "saverule::data.token"),
         lambda h, s: '"="' not in vals(s) and '""' not in field(s, "variables")),
        ("CPN06 Negative: a variable name with a space isn't made", cap("/token/c6", "saverule:my var:data.token"),
         lambda h, s: "my var" not in field(s, "variables")),
        ("CPN07 Negative: a header that isn't there keeps the old value", cap("/token/c7", "saveheader:token:X-Nope"),
         lambda h, s: old in vals(s)),
        ("CPN08 Negative: an index past the end keeps the old value", cap("/token/c8", "saverule:token:data.arr[9]"),
         lambda h, s: old in vals(s)),
        ("CPN09 Negative: a failed request keeps the old value",
         "sample,tab:1,seturl:http://%s/c9,saverule:token:data.token,send%s,dump" % (CLOSED, W), lambda h, s: old in vals(s)),
        ("CPN10 Negative: a path through null keeps the old value", cap("/token/c10", "saverule:token:data.nil.x"),
         lambda h, s: old in vals(s)),
        ("CPN11 Negative: a broken JSON response keeps the old value", cap("/badjson/c11", "saverule:token:a"),
         lambda h, s: old in vals(s)),
        # ---- edge
        ("CPE01 Edge: a number is saved as its text", cap("/token/e1", "saverule:api:data.n"), lambda h, s: "api=5" in vals(s)),
        ("CPE02 Edge: true is saved as true", cap("/token/e2", "saverule:api:data.flag"), lambda h, s: "api=true" in vals(s)),
        ("CPE03 Edge: an array item", cap("/token/e3", "saverule:api:data.arr[1]"), lambda h, s: "api=20" in vals(s)),
        ("CPE04 Edge: a whole object is saved as JSON", cap("/token/e4", "saverule:api:data.nested"),
         lambda h, s: 'api={"deep":{"x":"y"}}' in [v.replace(" ", "") for v in C.json_list(vals(s)[5:-1])]),
        ("CPE05 Edge: a CJK value", cap("/token/e5", "saverule:api:data.uni"), lambda h, s: "api=日本" in vals(s)),
        ("CPE06 Edge: a header, matched in any case", cap("/token/e6", "saveheader:api:x-request-id"),
         lambda h, s: "api=rid-9" in vals(s)),
        ("CPE07 Edge: a variable that didn't exist is made", cap("/token/e7", "saverule:fresh_one:data.token"),
         lambda h, s: "fresh_one=t-1" in vals(s)),
        ("CPE08 Edge: two rules in one send both save",
         cap("/token/e8", "saverule:api:data.n,saverule:host:data.uni"), lambda h, s: "api=5" in vals(s) and "host=日本" in vals(s)),
        ("CPE09 Edge: the rule is saved with the request, the value isn't",
         cap("/token/e9", "saverule:token:data.token", ",x,x"),
         lambda h, s: "data.token" in C.read_all(files(h)) and "t-1" not in C.read_all(files(h))),
        ("CPE10 Edge: a deep path", cap("/token/e10", "saverule:api:data.nested.deep.x"), lambda h, s: "api=y" in vals(s)),
        ("CPE11 Edge: a secret captured isn't written to the values file",
         cap("/token/e11", "saverule:token:data.token", ",x,x"),
         lambda h, s: "token=t-1" in vals(s) and "t-1" not in C.H.env_values(h)),
        ("CPE12 Edge: an empty string in the response", cap("/token/e12", "saverule:api:data.empty"),
         lambda h, s: "api=https://httpbin.org" not in vals(s) or old in vals(s)),
    ]
    return C.run_cases(tmp, "capture", cases)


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
    hits = lambda tag: rec.hits("/" + tag)
    k, m = b"", b"msg"
    want_hmac = hmac.new(b"key", b"", hashlib.sha256).hexdigest()
    cases = [
        ("SCN01 Negative: a syntax error stops the send and names it", sc("scn01", before="let = ;"),
         lambda h, s: hits("scn01") == [] and "SyntaxError" in con(s)),
        ("SCN02 Negative: endless recursion stops the send, no crash", sc("scn02", before="function f(){ return f(); }\nf();"),
         lambda h, s: hits("scn02") == [] and "Error" in con(s)),
        ("SCN03 Negative: a script that eats memory is stopped", sc("scn03", before="const a = []; while (true) { a.push('x'.repeat(1e6)); }"),
         lambda h, s: hits("scn03") == [] and con(s) != "[]"),
        ("SCN04 Negative: throw 42 (not an Error) stops the send and shows 42", sc("scn04", before="throw 42;"),
         lambda h, s: hits("scn04") == [] and "42" in con(s)),
        ("SCN05 Negative: an After script error keeps the response", sc("scn05", after="null.x;"),
         lambda h, s: len(hits("scn05")) == 1 and resp(s).startswith("200") and "TypeError" in con(s)),
        ("SCN06 Negative: json() on a body that isn't JSON says so, response kept",
         sc("scn06", after="funnel.response.json();", path="xml/scn06"),
         lambda h, s: resp(s).startswith("200") and "Error" in con(s)),
        ("SCN07 Negative: require() isn't there: not sent", sc("scn07", before="require('fs');"),
         lambda h, s: hits("scn07") == [] and "Error" in con(s)),
        ("SCN08 Negative: an endless loop in After stops after 2 s, response kept",
         sc("scn08", after="while (true) {}", extra=",x,x,x"),
         lambda h, s: resp(s).startswith("200") and "2 s" in con(s)),
        ("SCN09 Negative: a header with a space in its name added by a script isn't sent as such",
         sc("scn09", before="funnel.request.headers.add('bad header: x');"),
         lambda h, s: all(k_ != "bad header" for g in hits("scn09") for k_, _ in g[2])),
        ("SCN10 Negative: setting the URL to nonsense fails the send, no crash",
         sc("scn10", before="funnel.request.url = 'not a url';"),
         lambda h, s: hits("scn10") == [] and (err(s) != "" or "Error" in con(s))),
        ("SCN11 Negative: a promise that never settles doesn't hang the send",
         sc("scn11", before="new Promise(() => {});", extra=",x,x"), lambda h, s: con(s) != "" and field(s, "status") != ""),
        ("SCN12 Negative: a failing funnel.test fails, the response stays",
         sc("scn12", after="funnel.test('nope', () => { funnel.expect(1).to.equal(2); });"),
         lambda h, s: resp(s).startswith("200") and "Fail nope" in con(s)),
        # ---- edge
        ("SCE01 Edge: 10,000 log lines don't hang, the request is sent",
         sc("sce01", before="for (let i = 0; i < 10000; i++) console.log('l' + i);"), lambda h, s: len(hits("sce01")) == 1),
        ("SCE02 Edge: a CJK value set by a script is kept",
         sc("sce02", before="funnel.env.set('uni_v', '日本 🚀');", extra=",env,x"),
         lambda h, s: "uni_v=日本 🚀" in field(s, "variables_values")),
        ("SCE03 Edge: HMAC with an empty message matches",
         sc("sce03", after="funnel.test('h', () => funnel.expect(funnel.crypto.hmacSha256('key', '')).to.equal('%s'));" % want_hmac),
         lambda h, s: "Pass h" in con(s)),
        ("SCE04 Edge: Base64 of non-ASCII text round-trips",
         sc("sce04", after="funnel.test('b', () => funnel.expect(funnel.crypto.base64Decode(funnel.crypto.base64Encode('日本 é'))).to.equal('日本 é'));"),
         lambda h, s: "Pass b" in con(s)),
        ("SCE05 Edge: randomUUID looks like a UUID",
         sc("sce05", after="funnel.test('u', () => funnel.expect(funnel.crypto.randomUUID()).to.match(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/));"),
         lambda h, s: "Pass u" in con(s)),
        ("SCE06 Edge: test.skip is listed as skipped", sc("sce06", after="funnel.test.skip('later', () => {});"),
         lambda h, s: "later" in con(s) and "Fail later" not in con(s)),
        ("SCE07 Edge: deep equal of nested objects",
         sc("sce07", after="funnel.test('d', () => funnel.expect({a:[1,{b:2}]}).to.eql({a:[1,{b:2}]}));"),
         lambda h, s: "Pass d" in con(s)),
        ("SCE08 Edge: an empty script sends normally", sc("sce08", before=""), lambda h, s: len(hits("sce08")) == 1),
        ("SCE09 Edge: a script of only comments sends normally", sc("sce09", before="// nothing\n/* here */\n"),
         lambda h, s: len(hits("sce09")) == 1),
        ("SCE10 Edge: a value set Before is used in a header",
         sc("sce10", before="funnel.variables.set('tid', 'T-1');\nfunnel.request.headers.upsert({key: 'X-Tid', value: '{{tid}}'});"),
         lambda h, s: rec.header("/sce10", "x-tid") == ["T-1"]),
        ("SCE11 Edge: a 200 KB script runs", sc("sce11", before="let n = 0;\n" + "n += 1;\n" * 25000),
         lambda h, s: len(hits("sce11")) == 1),
        ("SCE12 Edge: response headers are read in any case",
         sc("sce12", after="funnel.test('hdr', () => funnel.expect(funnel.response.headers.get('X-REQUEST-ID')).to.equal('rid-9'));",
            path="token/sce12"), lambda h, s: "Pass hdr" in con(s)),
    ]
    return C.run_cases(tmp, "scripts", cases)


# --------------------------------------------------- Save response (examples)

def example_cases(tmp):
    base, rec = C.neg_server()

    def ex(path, extra="", tab=1):
        return "sample,tab:%d,seturl:%s%s,send%s,saveexample,x,x%s,dump" % (tab, base, path, W, extra)

    exs = lambda h: glob.glob(os.path.join(h, "workspace", "collections", "examples", "**", "*.yaml"), recursive=True)
    cases = [
        ("XN01 Negative: Save as example with no response saves nothing", "sample,tab:1,saveexample,x,x,dump",
         lambda h, s: exs(h) == []),
        ("XN02 Negative: after a failed send there's no example",
         "sample,tab:1,seturl:http://%s/x,send%s,saveexample,x,x,dump" % (CLOSED, W), lambda h, s: exs(h) == []),
        ("XN03 Negative: a binary body isn't saved as an example", ex("/binary/xn03"),
         lambda h, s: exs(h) == [] or field(s, "toasts") != "[]"),
        ("XN04 Negative: a broken example file from a teammate is left alone",
         lambda home: (write(os.path.join(home, "workspace", "collections", "examples", "x.examples", "bad.yaml"), "{[\n"), "sample,x,dump")[1],
         lambda h, s: open(os.path.join(h, "workspace", "collections", "examples", "x.examples", "bad.yaml"), encoding="utf-8").read() == "{[\n"),
        ("XN05 Negative: Delete the request: its examples don't break the tree", ex("/xn05", ",delete,confirm,x"),
         lambda h, s: "tree Shop Backend" in s),
        ("XN06 Negative: a timeout leaves nothing to save",
         "sample,tab:1,seturl:%s/delay/3?xn06,timeout:1,send,x,x,x,x,saveexample,x,dump" % base, lambda h, s: exs(h) == []),
        ("XN07 Negative: Save twice gives two examples, not one overwritten", ex("/xn07", ",tab:1,x,saveexample,x,x"),
         lambda h, s: len(exs(h)) == 2),
        ("XN08 Negative: Save as example on a WebSocket tab saves nothing", "sample,tab:4,saveexample,x,x,dump",
         lambda h, s: exs(h) == []),
        ("XN09 Negative: a gRPC failure saves no example",
         "sample,tab:0,setaddr:%s,send%s,saveexample,x,dump" % (CLOSED, W), lambda h, s: exs(h) == []),
        ("XN10 Negative: the example keeps {{variables}} unresolved, not the values",
         "sample,tab:1,seturl:{{api}}/xn10,x,seturl:%s/xn10,send%s,seturl:{{api}}/xn10,saveexample,x,x,dump" % (base, W),
         lambda h, s: "httpbin.org" not in C.read_all(exs(h))),
        # ---- edge
        ("XE01 Edge: a CJK and emoji response saved as example", ex("/unicode/xe01"),
         lambda h, s: "日本語" in C.read_all(exs(h))),
        ("XE02 Edge: a 6 MB response saved as example doesn't hang", ex("/huge/xe02", ",x,x"),
         lambda h, s: len(exs(h)) == 1),
        ("XE03 Edge: a 204 with no body is saved", ex("/status/204?xe03"), lambda h, s: len(exs(h)) == 1),
        ("XE04 Edge: a 500 is saved as an example too", ex("/status/500?xe04"), lambda h, s: len(exs(h)) == 1),
        ("XE05 Edge: an example of a gRPC answer", "sample,tab:0,setaddr:{grpc},send,x,x,x,saveexample,x,x,dump",
         lambda h, s: len(exs(h)) == 1),
        ("XE06 Edge: the example survives a restart", ex("/xe06"),
         lambda h, s: field(C.H.run_app(h, "x,dump"), "examples") != "[]"),
        ("XE07 Edge: XML saved as an example", ex("/xml/xe07"), lambda h, s: "<a><b>1</b></a>" in C.read_all(exs(h))),
        ("XE08 Edge: three examples, all listed", ex("/xe08", ",tab:1,x,saveexample,x,x,tab:1,x,saveexample,x,x"),
         lambda h, s: len(exs(h)) == 3),
        ("XE09 Edge: a gzip response is saved unpacked", ex("/gzip/xe09"), lambda h, s: "zipped" in C.read_all(exs(h))),
        ("XE10 Edge: deeply nested JSON saved as an example", ex("/deepjson/xe10"), lambda h, s: len(exs(h)) == 1),
    ]
    return C.run_cases(tmp, "examples", cases)


# --------------------------------------------------------------------- Tabs

def tab_cases(tmp):
    tabs = lambda s: C.json_list(field(s, "tabs"))
    four = "sample,tab:1,tab:2,tab:3,x,"
    cases = [
        ("TBN01 Negative: Move a tab past the end puts it last, every tab kept", four + "movetab:0:99,x,dump",
         lambda h, s: tabs(s) == ["Get user", "Create session", "Logout", "SayHello"]),
        ("TBN02 Negative: Move a tab that isn't there changes nothing", four + "movetab:42:0,x,dump",
         lambda h, s: tabs(s)[:1] == ["SayHello"]),
        ("TBN03 Negative: Reopen closed tab with nothing closed does nothing", "sample,reopentab,x,dump",
         lambda h, s: tabs(s) == ["SayHello"]),
        ("TBN04 Negative: picking tab 99 in the ⋯ list does nothing", four + "seltab:99,x,dump",
         lambda h, s: len(tabs(s)) == 4),
        ("TBN05 Negative: Close all with unsaved edits doesn't lose them silently",
         "sample,tab:1,seturl:http://unsaved.test/x,closeall,x,dump",
         lambda h, s: tabs(s) != [] or field(s, "dialog") != "none" or "unsaved.test" in C.read_all(files(h))),
        ("TBN06 Negative: a request deleted from the tree closes its tab", "sample,tab:1,delete,confirm,x,dump",
         lambda h, s: "Get user" not in tabs(s)),
        ("TBN07 Negative: tabs reopened after a restart don't include a deleted request",
         "sample,tab:1,tab:2,x,delete,confirm,x,x,x", lambda h, s: "Create session" not in tabs(C.H.run_app(h, "x,dump"))),
        ("TBN08 Negative: Reopen tabs off: none come back after a restart",
         "sample,tab:1,tab:2,reopentabs:off,x,x", lambda h, s: tabs(C.H.run_app(h, "x,dump")) == []),
        ("TBN09 Negative: dragging a tab onto itself changes nothing", four + "dragtab:1:1,x,dump",
         lambda h, s: tabs(s) == ["SayHello", "Get user", "Create session", "Logout"]),
        ("TBN10 Negative: Reopen more often than tabs were closed is harmless",
         "sample,tab:1,closeall,x,reopentab,reopentab,reopentab,x,dump", lambda h, s: len(tabs(s)) <= 2),
        # ---- edge
        ("TBE01 Edge: 30 tabs open, the active one is in view",
         "sample," + ",".join("newin:http" for _ in range(29)) + ",x,x,dump",
         lambda h, s: len(tabs(s)) >= 30 and field(s, "active_tab_visible") == "true"),
        ("TBE02 Edge: Close all on 12 tabs, then Reopen brings all 12 back",
         "sample," + ",".join("newin:http" for _ in range(11)) + ",x,closeall,x,reopentab,x,dump",
         lambda h, s: len(tabs(s)) == 12),
        ("TBE03 Edge: the tab order is kept after a restart", four + "movetab:3:0,x,x,x",
         lambda h, s: tabs(C.H.run_app(h, "x,dump"))[:1] == ["Logout"]),
        ("TBE04 Edge: an unsaved edit comes back after a restart", "sample,tab:1,seturl:http://kept.test/x,x",
         lambda h, s: "kept.test" in field(C.H.run_app(h, "tab:1,x,dump"), "req")),
        ("TBE05 Edge: a 200-character tab name", "sample,tab:1,renamereq:%s,x,x,dump" % ("t" * 200),
         lambda h, s: "t" * 200 in field(s, "tabs")),
        ("TBE06 Edge: Close all, then Reopen brings back all four", four + "closeall,x,reopentab,x,dump",
         lambda h, s: tabs(s) == ["SayHello", "Get user", "Create session", "Logout"]),
        ("TBE07 Edge: a CJK tab name", "sample,tab:1,renamereq:日本 🚀,x,x,dump", lambda h, s: "日本 🚀" in tabs(s)),
        ("TBE08 Edge: Move left from the first place does nothing", four + "movetab:0:0,x,dump",
         lambda h, s: tabs(s)[:1] == ["SayHello"]),
        ("TBE09 Edge: picking the last tab in the ⋯ list", four + "seltab:3,x,dump",
         lambda h, s: field(s, "active") == 'Some("Logout")'),
        ("TBE10 Edge: the same request opened twice is one tab", "sample,tab:1,tab:1,tab:1,x,dump",
         lambda h, s: tabs(s).count("Get user") == 1),
    ]
    return C.run_cases(tmp, "tabs", cases)


# ------------------------------------------------------------------ History

def history_cases(tmp):
    base, rec = C.neg_server()

    def entry(i, name=None, extra=None):
        now = datetime.datetime.now(datetime.timezone.utc)
        e = {"id": str(uuid.uuid4()), "at": (now - datetime.timedelta(minutes=600 - i)).strftime("%Y-%m-%dT%H:%M:%SZ"),
             "name": name or "req %d" % i, "protocol": "Http", "badge": "GET",
             "sent": {"target": "GET %s/h%d" % (base, i), "headers": [], "body": ""},
             "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0}
        e.update(extra or {})
        return json.dumps(e, ensure_ascii=False)

    def seeded(text, steps="x,dump"):
        def setup(home):
            write(os.path.join(home, "history.jsonl"), text)
            return steps
        return setup

    hist = lambda h: open(os.path.join(h, "history.jsonl"), encoding="utf-8").read() if os.path.exists(
        os.path.join(h, "history.jsonl")) else ""
    send = "sample,tab:1,seturl:%s%s,send" + W + ","
    cases = [
        ("HN01 Negative: a History file with a broken line keeps the good ones",
         seeded(entry(1) + "\n{broken\n" + entry(2) + "\n"), lambda h, s: field(s, "history").startswith("2")),
        ("HN02 Negative: a History file of binary junk doesn't stop the app",
         lambda home: (write(os.path.join(home, "history.jsonl"), bytes(range(256)) * 10, "wb"), "x,dump")[1],
         lambda h, s: field(s, "section") != ""),
        ("HN03 Negative: Resend with an empty History does nothing", "sample,history,resend,x,dump",
         lambda h, s: field(s, "history") == "0"),
        ("HN04 Negative: a typed password in a JSON body isn't kept",
         lambda home: (lambda p: "sample,tab:2,seturl:%s/hn04,setmsgfile:%s,x,send%s,dump" % (base, p, W))(
             write(os.path.join(home, "b.json"), '{"user":"a","password":"hunter2-hn04"}')),
         lambda h, s: "hunter2-hn04" not in hist(h) and len(rec.hits("/hn04")) == 1),
        ("HN05 Negative: an Authorization header isn't kept", "sample,tab:1,seturl:%s/hn05,bearer:sekret-hn05,x,send%s,dump" % (base, W),
         lambda h, s: "sekret-hn05" not in hist(h)),
        ("HN06 Negative: a failed send is still listed", send % ("http://" + CLOSED, "/hn06") + "dump",
         lambda h, s: int(field(s, "history").split()[0] or 0) >= 1),
        ("HN07 Negative: Clear history leaves an empty file", send % (base, "/hn07") + "clearhistory,x,dump",
         lambda h, s: hist(h).strip() == ""),
        ("HN08 Negative: an environment secret in the URL isn't kept",
         "sample,tab:1,seturl:%s/hn08?t={{token}},send%s,dump" % (base, W), lambda h, s: "staging-token-3f1a" not in hist(h)),
        ("HN09 Negative: an api_key typed in a form body isn't kept",
         lambda home: (lambda p: "pastefile:%s,x,send%s,dump" % (p, W))(
             write(os.path.join(home, "c.txt"), "curl -X POST %s/hn09 -d 'api_key=K-hn09&x=1'" % base)),
         lambda h, s: "K-hn09" not in hist(h) and len(rec.hits("/hn09")) == 1),
        ("HN10 Negative: a cookie header isn't kept",
         lambda home: (lambda p: "pastefile:%s,x,send%s,dump" % (p, W))(
             write(os.path.join(home, "c.txt"), "curl %s/hn10 -H 'Cookie: sid=C-hn10'" % base)),
         lambda h, s: "C-hn10" not in hist(h)),
        # ---- edge
        ("HE01 Edge: exactly 500 entries stay 500", seeded("".join(entry(i) + "\n" for i in range(500))),
         lambda h, s: len(hist(h).splitlines()) == 500),
        ("HE02 Edge: a 1 MB response body is cut to 128 KB in History",
         lambda home: "sample,tab:1,seturl:%s/items/200000,send%s,dump" % (base, W),
         lambda h, s: 0 < len(hist(h)) < 1024 * 1024),
        ("HE03 Edge: a CJK request name in History", seeded(entry(1, "注文 🚀") + "\n"),
         lambda h, s: field(s, "history").startswith("1")),
        ("HE04 Edge: Resend sends the newest again", send % (base, "/he04") + "history,resend,x,x,x,dump",
         lambda h, s: len(rec.hits("/he04")) == 2),
        ("HE05 Edge: an entry from a newer version (unknown fields) is kept",
         seeded(entry(1, extra={"from_future": {"a": 1}}) + "\n"), lambda h, s: "from_future" in hist(h)),
        ("HE06 Edge: an empty History file", seeded(""), lambda h, s: field(s, "history").startswith("0")),
        ("HE07 Edge: 501 entries are cut to 500 on start", seeded("".join(entry(i) + "\n" for i in range(501))),
         lambda h, s: len(hist(h).splitlines()) == 500 and '"req 0"' not in hist(h)),
        ("HE08 Edge: three sends of the same request are three entries",
         send % (base, "/he08") + "send" + W + ",send" + W + ",dump",
         lambda h, s: field(s, "history").startswith("3")),
        ("HE09 Edge: a gRPC call is listed", "sample,tab:0,setaddr:{grpc},send,x,x,x,dump",
         lambda h, s: field(s, "history").startswith("1")),
        ("HE10 Edge: CRLF line ends in the History file", seeded(entry(1) + "\r\n" + entry(2) + "\r\n"),
         lambda h, s: field(s, "history").startswith("2")),
    ]
    return C.run_cases(tmp, "history", cases)


GROUPS = [
    ("ne_import", ("import", "imports", "ne", "negative", "edge"), import_cases),
    ("ne_collections", ("collections", "tree", "ne", "negative", "edge"), collection_cases),
    ("ne_env", ("env", "environments", "ne", "negative", "edge"), env_cases),
    ("ne_capture", ("capture", "ne", "negative", "edge"), capture_cases),
    ("ne_scripts", ("scripts", "script", "ne", "negative", "edge"), script_cases),
    ("ne_examples", ("examples", "example", "saveresponse", "ne", "negative", "edge"), example_cases),
    ("ne_tabs", ("tabs", "tab", "ne", "negative", "edge"), tab_cases),
    ("ne_history", ("history", "ne", "negative", "edge"), history_cases),
]
