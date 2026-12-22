//! Request scripts on QuickJS: a fresh runtime per run, the `funnel` API
//! (what Postman's `pm` offers, under Funnel's name) written in JS on top of
//! the input, a time and memory limit, and the line in the user's script
//! when it throws.

use funnel_application::ports::ScriptRunner;
use funnel_domain::script::{Phase, ScriptError, ScriptInput, ScriptOutput, ScriptRequest, ScriptTest};
use rquickjs::{CatchResultExt, CaughtError, Context, Function, Runtime};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// A script that runs longer is stopped (an endless loop must not hang Send).
const TIME_LIMIT: Duration = Duration::from_secs(2);
/// The engine checks the limit only between steps: a runaway regular
/// expression never gets there, so its thread is left behind.
const GIVE_UP: Duration = Duration::from_secs(4);
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

/// The `funnel` API. Its functions are named `funnel_…`, so an error's stack
/// can skip them and point at the user's line.
const PRELUDE: &str = r#"
(function () {
  const input = JSON.parse(__input);
  const before = input.phase === "before";
  // No prototype: `constructor` and `toString` aren't variables.
  const bare = function funnel_bare(pairs) { return Object.assign(Object.create(null), Object.fromEntries(pairs)); };
  const vars = bare(input.vars);
  const globals = bare(input.globals);
  const local = bare([]);
  const out = { sets: [], globalSets: [], localSets: [], logs: [], tests: [], empty: [], skip: false, request: null };
  globalThis.__out = out;
  const own = Object.prototype.hasOwnProperty;
  const text = function funnel_text(v) {
    return typeof v === "string" ? v : v === undefined ? "undefined" : JSON.stringify(v);
  };
  const show = function funnel_show(v) {
    try { const s = JSON.stringify(v); return s === undefined ? String(v) : s; } catch (e) { return String(v); }
  };
  // `show`: an object that holds itself is logged too, not thrown at the script.
  const log = function funnel_log(...a) {
    out.logs.push(a.map(function funnel_logged(v) { return typeof v === "string" ? v : show(v); }).join(" "));
  };
  globalThis.console = { log, info: log, warn: log, error: log, debug: log };

  // Variables: this send's own (variables.set), then the environment, then Globals.
  const read = function funnel_read(name) {
    name = String(name);
    if (own.call(local, name)) return local[name];
    const v = vars[name];
    if (v === undefined || v === "") {
      if (!out.empty.includes(name)) out.empty.push(name);
      return undefined;
    }
    return v;
  };
  // As a send fills them in: a variable, or a value Funnel makes up
  // ({{$randomInt 2 99}}). A made-up one is no variable: reading it by
  // name isn't "empty".
  const replaceIn = function funnel_replace_in(s) {
    return String(s).replace(/\{\{\s*([^{}]+?)\s*\}\}/g, function funnel_sub(m, n) {
      const made = __dynamic(n);
      if (made != null && !own.call(local, n) && vars[n] === undefined) return made;
      const v = read(n);
      return v === undefined ? m : v;
    });
  };
  // A name `{{name}}` can stand for. An empty one made a variable nobody
  // could use or see a name of on the Environments page.
  const named = function funnel_named(name) {
    name = String(name);
    if (name.trim() === "" || name.includes("{{") || name.includes("}}")) {
      throw new Error("a variable needs a name (got " + JSON.stringify(name) + ")");
    }
    if (!__valid_name(name)) {
      throw new Error("a variable's name takes letters, digits, _ - and . only (got " + JSON.stringify(name) + ")");
    }
    return name;
  };
  // A value a variable can hold. A function or `undefined` has no text, and
  // an object is rarely meant: saved, it was "[object Object]" in a URL.
  const valued = function funnel_valued(name, v) {
    if (typeof v === "string") return v;
    if (typeof v === "number" || typeof v === "boolean") return String(v);
    const got = v === null ? "null" : Array.isArray(v) ? "a list" : typeof v === "object" ? "an object" : typeof v === "function" ? "a function" : typeof v;
    throw new Error("the value of " + name + " must be a text, a number or true/false (got " + got + "). Use JSON.stringify() to keep an object as text.");
  };

  const headerList = function funnel_header_list(pairs, writable) {
    const list = pairs.map(function funnel_pair(p) { return { key: p[0], value: p[1] }; });
    const at = function funnel_at(k) {
      k = String(k).toLowerCase();
      return list.findIndex(function funnel_same(h) { return h.key.toLowerCase() === k; });
    };
    const entry = function funnel_entry(h) {
      if (typeof h === "string") {
        const i = h.indexOf(":");
        return { key: (i < 0 ? h : h.slice(0, i)).trim(), value: i < 0 ? "" : h.slice(i + 1).trim() };
      }
      return { key: String(h.key), value: text(h.value) };
    };
    const api = {
      get: function funnel_hget(k) { const i = at(k); return i < 0 ? undefined : list[i].value; },
      has: function funnel_hhas(k) { return at(k) >= 0; },
      all: function funnel_hall() { return list.map(function funnel_copy(h) { return { key: h.key, value: h.value }; }); },
      toObject: function funnel_hobj() {
        const o = {};
        list.forEach(function funnel_put(h) { o[h.key] = h.value; });
        return o;
      },
    };
    if (writable) {
      api.add = function funnel_hadd(h) { list.push(entry(h)); };
      api.upsert = function funnel_hupsert(h) {
        const e = entry(h);
        const i = at(e.key);
        if (i < 0) list.push(e); else list[i].value = e.value;
      };
      api.remove = function funnel_hremove(k) {
        for (let i = at(k); i >= 0; i = at(k)) list.splice(i, 1);
      };
    }
    return { api, list };
  };

  const req = input.request;
  const reqHeaders = headerList(req.headers, before);
  const request = {
    name: req.name,
    method: req.method,
    url: req.url,
    body: req.body,
    headers: reqHeaders.api,
  };
  if (!before) Object.freeze(request);
  // Promises that failed with nobody listening.
  const rejected = new Map();
  globalThis.__rejected = function funnel_rejected(promise, reason, handled) {
    if (handled) rejected.delete(promise); else rejected.set(promise, reason);
  };
  globalThis.__finish = function funnel_finish() {
    for (const reason of rejected.values()) throw reason;
    if (before) {
      out.request = [String(request.method), String(request.url), text(request.body),
        reqHeaders.list.map(function funnel_back(h) { return [h.key, h.value]; })];
    }
  };

  // A word that isn't there is an error: `to.be.ture` must not pass.
  const strict = function funnel_strict(target, what, from) {
    return new Proxy(target, {
      get: function funnel_word(t, k) {
        const o = from || t;
        if (typeof k === "symbol" || k in o || k === "then" || k === "toJSON") return o[k];
        throw new Error(what + " has no \"" + k + "\"");
      },
    });
  };

  // expect(): the usual Chai chains.
  const deepEqual = function funnel_deep_equal(a, b) {
    if (a === b || (a !== a && b !== b)) return true;
    if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
    if (typeName(a) !== typeName(b)) return false;
    if (a instanceof Date) return deepEqual(a.getTime(), b.getTime());
    if (a instanceof RegExp) return String(a) === String(b);
    const ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    return ka.every(function funnel_key(k) { return own.call(b, k) && deepEqual(a[k], b[k]); });
  };
  const typeName = function funnel_type(v) {
    if (v === null) return "null";
    return typeof v === "object" ? Object.prototype.toString.call(v).slice(8, -1).toLowerCase() : typeof v;
  };
  // `a.b[0].c`
  const dig = function funnel_dig(v, path) {
    return String(path).split(/[.[\]]+/).filter(Boolean)
      .reduce(function funnel_step(o, k) { return o === null || o === undefined ? undefined : o[k]; }, v);
  };
  const expect = function funnel_expect(actual, note) {
    let negate = false, deep = false, nested = false, any = false, contains = false, onLength = false;
    const chain = {};
    const self = strict(chain, "expect()");
    const fail = function funnel_fail(msg) { throw new Error(note ? note + ": " + msg : msg); };
    const check = function funnel_check(ok, what) {
      if (Boolean(ok) === negate) fail("expected " + show(actual) + (negate ? " not " : " ") + what);
      return self;
    };
    const word = function funnel_word(name, get) { Object.defineProperty(chain, name, { get, enumerable: true }); };
    const flag = function funnel_flag(name, set) { word(name, function funnel_set() { set(); return self; }); };
    // Both a word and a function: `an("array")`, `an.instanceof(Array)`.
    const both = function funnel_both(names, f, set) {
      names.forEach(function funnel_name(name) {
        word(name, function funnel_get() { if (set) set(); return strict(f, "expect()", self); });
      });
    };
    ["to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "does", "but", "still", "also"]
      .forEach(function funnel_link(w) { flag(w, function funnel_nothing() {}); });
    flag("not", function funnel_not() { negate = true; });
    flag("deep", function funnel_deep() { deep = true; });
    flag("nested", function funnel_nested() { nested = true; });
    flag("own", function funnel_own() {});
    flag("all", function funnel_all() { any = false; });
    flag("any", function funnel_any() { any = true; });
    word("ok", function funnel_ok() { return check(actual, "to be truthy"); });
    word("true", function funnel_true() { return check(actual === true, "to be true"); });
    word("false", function funnel_false() { return check(actual === false, "to be false"); });
    word("null", function funnel_null() { return check(actual === null, "to be null"); });
    word("undefined", function funnel_undefined() { return check(actual === undefined, "to be undefined"); });
    word("NaN", function funnel_nan() { return check(Number.isNaN(actual), "to be NaN"); });
    word("finite", function funnel_finite() { return check(Number.isFinite(actual), "to be a finite number"); });
    ["exist", "exists"].forEach(function funnel_name(w) {
      word(w, function funnel_exist() { return check(actual !== null && actual !== undefined, "to exist"); });
    });
    word("empty", function funnel_empty() {
      let n;
      if (typeof actual === "string" || Array.isArray(actual)) n = actual.length;
      else if (actual instanceof Map || actual instanceof Set) n = actual.size;
      else if (typeName(actual) === "object") n = Object.keys(actual).length;
      else fail("expected a text, an array or an object, got " + show(actual));
      return check(n === 0, "to be empty");
    });
    const same = function funnel_same(a, b) { return deep ? deepEqual(a, b) : a === b; };
    const equal = function funnel_equal(v) {
      return check(same(actual, v), "to " + (deep ? "deeply " : "") + "equal " + show(v));
    };
    const eql = function funnel_eql(v) { return check(deepEqual(actual, v), "to deeply equal " + show(v)); };
    both(["a", "an"], function funnel_a(t) { return check(typeName(actual) === String(t).toLowerCase(), "to be a " + t); });
    both(["include", "includes", "contain", "contains"], function funnel_include(v) {
      contains = false;
      let ok;
      if (typeof actual === "string") ok = actual.includes(v);
      else if (Array.isArray(actual)) ok = actual.some(function funnel_has(x) { return deepEqual(x, v); });
      else if (actual && typeof actual === "object" && v && typeof v === "object")
        ok = Object.keys(v).every(function funnel_sub_has(k) { return deepEqual(actual[k], v[k]); });
      else fail("expected a text, an array or an object, got " + show(actual));
      return check(ok, "to include " + show(v));
    }, function funnel_contains() { contains = true; });
    const size = function funnel_size() {
      if (actual instanceof Map || actual instanceof Set) return actual.size;
      if (actual === null || actual === undefined || typeof actual.length !== "number")
        fail("expected " + show(actual) + " to have a length");
      return actual.length;
    };
    both(["lengthOf", "length"], function funnel_length(n) {
      onLength = false;
      return check(size() === n, "to have length " + n);
    }, function funnel_on_length() { onLength = true; });
    const number = function funnel_number(v) {
      if (typeof v !== "number" && !(v instanceof Date)) fail("expected a number or a date, got " + show(v));
      return Number(v);
    };
    const compare = function funnel_compare(names, what, ok) {
      names.forEach(function funnel_name(name) {
        chain[name] = function funnel_compared(...ns) {
          const v = number(onLength ? size() : actual);
          return check(ok(v, ...ns.map(number)), (onLength ? "to have a length " : "to be ") + what + " " + ns.map(show).join(".."));
        };
      });
    };
    compare(["above", "gt", "greaterThan"], "above", function funnel_above(v, n) { return v > n; });
    compare(["below", "lt", "lessThan"], "below", function funnel_below(v, n) { return v < n; });
    compare(["least", "gte", "greaterThanOrEqual"], "at least", function funnel_least(v, n) { return v >= n; });
    compare(["most", "lte", "lessThanOrEqual"], "at most", function funnel_most(v, n) { return v <= n; });
    compare(["within"], "within", function funnel_within(v, lo, hi) { return v >= lo && v <= hi; });
    const closeTo = function funnel_close(n, by) {
      return check(Math.abs(number(actual) - number(n)) <= number(by), "to be within " + by + " of " + n);
    };
    const instance = function funnel_instance(c) { return check(actual instanceof c, "to be an instance of " + c.name); };
    const satisfy = function funnel_satisfy(f) { return check(f(actual), "to satisfy the check"); };
    const property = function funnel_property(name, ...value) {
      if (actual === null || actual === undefined) fail("expected " + show(actual) + " to be something with properties");
      const v = nested ? dig(actual, name) : actual[name];
      const has = nested ? v !== undefined : name in Object(actual);
      if (value.length === 0) check(has, "to have property " + show(name));
      else check(has && deepEqual(v, value[0]), "to have property " + show(name) + " of " + show(value[0]));
      // What follows is about the property: `property("a").that.equals(1)`.
      if (!negate) actual = v;
      return self;
    };
    const thrown = function funnel_throw(...want) {
      let e, threw = false;
      try { actual(); } catch (x) { e = x; threw = true; }
      const message = e && e.message !== undefined ? String(e.message) : String(e);
      const ok = threw && want.every(function funnel_want(w) {
        if (w instanceof RegExp) return w.test(message);
        return typeof w === "function" ? e instanceof w : message.includes(String(w && w.message || w));
      });
      return check(ok, "to throw" + (threw ? " that (it threw " + message + ")" : ""));
    };
    const keys = function funnel_keys(...k) {
      const ks = (Array.isArray(k[0]) ? k[0] : k[0] && typeof k[0] === "object" ? Object.keys(k[0]) : k).map(String);
      if (!actual || typeof actual !== "object") fail("expected an object, got " + show(actual));
      if (ks.length === 0) fail("keys() needs at least one key");
      const has = function funnel_has_key(x) { return own.call(actual, x); };
      const ok = any ? ks.some(has) : ks.every(has) && (contains || Object.keys(actual).length === ks.length);
      return check(ok, "to " + (contains ? "include" : "have") + (any ? " any of the" : "") + " keys " + show(ks));
    };
    const members = function funnel_members(list) {
      if (!Array.isArray(actual)) fail("expected an array, got " + show(actual));
      const left = actual.slice();
      const ok = list.every(function funnel_member(x) {
        const i = left.findIndex(function funnel_is(y) { return same(x, y); });
        if (i >= 0) left.splice(i, 1);
        return i >= 0;
      });
      return check(ok && (contains || left.length === 0), "to " + (contains ? "include" : "have") + " the members " + show(list));
    };
    Object.assign(chain, {
      equal, equals: equal, eq: equal, eql, eqls: eql, closeTo, approximately: closeTo,
      instanceof: instance, instanceOf: instance, satisfy, satisfies: satisfy,
      property, ownProperty: property, haveOwnProperty: property,
      throw: thrown, throws: thrown, Throw: thrown, keys, key: keys, members,
      string: function funnel_string(s) { return check(typeof actual === "string" && actual.includes(s), "to contain " + show(s)); },
      match: function funnel_match(re) { return check(new RegExp(re).test(String(actual)), "to match " + String(re)); },
      oneOf: function funnel_one_of(list) { return check(list.some(function funnel_is(x) { return deepEqual(x, actual); }), "to be one of " + show(list)); },
    });
    return self;
  };
  expect.fail = function funnel_expect_fail(msg) { throw new Error(msg === undefined ? "expect.fail()" : String(msg)); };

  const res = input.response;
  let response;
  if (res) {
    const resHeaders = headerList(res.headers, false).api;
    const json = function funnel_body_json() {
      try { return JSON.parse(res.body); } catch (e) { return undefined; }
    };
    const assertions = function funnel_assertions(negate) {
      const check = function funnel_response_check(ok, what, got) {
        if (Boolean(ok) !== negate) return true;
        throw new Error("expected response " + (negate ? "not " : "") + what + (got === undefined || negate ? "" : " but got " + got));
      };
      const have = {
        status: function funnel_rstatus(want) {
          const got = typeof want === "string" ? res.statusText : res.status;
          return check(got === want, "to have status " + want, got);
        },
        header: function funnel_rheader(k, v) {
          if (v === undefined || !resHeaders.has(k)) return check(v === undefined && resHeaders.has(k), "to have header " + k);
          return check(resHeaders.get(k) === String(v), "to have header " + k + " of " + show(v), show(resHeaders.get(k)));
        },
        body: function funnel_rbody(s) {
          if (s === undefined) return check(res.body !== "", "to have a body");
          const ok = s instanceof RegExp ? s.test(res.body) : res.body === String(s);
          return check(ok, "to have the body " + String(s));
        },
        jsonBody: function funnel_rjson(...want) {
          const v = json();
          if (v === undefined) return check(false, "to have a JSON body");
          if (want.length === 0) return check(true, "to have a JSON body");
          if (typeof want[0] === "object") return check(deepEqual(v, want[0]), "to have the JSON body " + show(want[0]));
          const at = dig(v, want[0]);
          if (want.length === 1) return check(at !== undefined, "to have " + want[0] + " in its JSON body");
          return check(deepEqual(at, want[1]), "to have " + want[0] + " of " + show(want[1]) + " in its JSON body", show(at));
        },
      };
      const be = {};
      // gRPC: 0 is OK, the codes above it are errors.
      const grpc = res.status < 100;
      const between = function funnel_between(lo, hi) { return !grpc && res.status >= lo && res.status < hi; };
      const good = grpc ? res.status === 0 : between(200, 300);
      const states = {
        ok: good, success: good, info: between(100, 200), redirection: between(300, 400), clientError: between(400, 500),
        serverError: between(500, 600), error: grpc ? !good : between(400, 600), accepted: res.status === 202,
        badRequest: res.status === 400, unauthorized: res.status === 401, forbidden: res.status === 403,
        notFound: res.status === 404, rateLimited: res.status === 429,
      };
      Object.keys(states).forEach(function funnel_state(name) {
        Object.defineProperty(be, name, { get: function funnel_rbe() { return check(states[name], "to be " + name, res.status); } });
      });
      Object.defineProperty(be, "json", { get: function funnel_rbe() { return check(json() !== undefined, "to be JSON"); } });
      Object.defineProperty(be, "withBody", { get: function funnel_rbe() { return check(res.body !== "", "to have a body"); } });
      return { have: strict(have, "response.to.have"), be: strict(be, "response.to.be") };
    };
    response = {
      code: res.status,
      status: res.status,
      statusText: res.statusText,
      responseTime: res.time,
      size: res.size,
      headers: resHeaders,
      text: function funnel_rtext() { return res.body; },
      json: function funnel_json() { return JSON.parse(res.body); },
      to: strict({ ...assertions(false), not: strict(assertions(true), "response.to.not") }, "response.to"),
    };
  }

  const test = function funnel_test(name, fn) {
    const result = [String(name), "fail", "the test never finished", ""];
    out.tests.push(result);
    const pass = function funnel_pass() { result[1] = "pass"; result[2] = ""; };
    const fail = function funnel_fail(e) {
      // Text whatever was thrown: `throw {message: 404}`.
      result[2] = String(e && e.message ? e.message : e);
      result[3] = String((e && e.stack) || "");
    };
    try {
      const r = fn();
      if (r && typeof r.then === "function") r.then(pass, fail); else pass();
    } catch (e) {
      fail(e);
    }
  };
  test.skip = function funnel_test_skip(name) { out.tests.push([String(name), "skip", "", ""]); };

  globalThis.funnel = {
    env: {
      get: read,
      has: function funnel_env_has(n) { return read(n) !== undefined; },
      set: function funnel_set(name, value) {
        name = named(name);
        value = valued(name, value);
        vars[name] = value;
        out.sets.push([name, value]);
      },
      replaceIn,
    },
    globals: {
      get: function funnel_gget(n) { const v = globals[String(n)]; return v === "" ? undefined : v; },
      has: function funnel_ghas(n) { return own.call(globals, String(n)) && globals[String(n)] !== ""; },
      set: function funnel_gset(name, value) {
        name = named(name);
        value = valued(name, value);
        globals[name] = value;
        if (!own.call(vars, name) || vars[name] === "") vars[name] = value;
        out.globalSets.push([name, value]);
      },
    },
    variables: {
      get: read,
      has: function funnel_vhas(n) { return read(n) !== undefined; },
      set: function funnel_vset(name, value) {
        name = named(name);
        local[name] = valued(name, value);
        out.localSets.push([name, local[name]]);
      },
      replaceIn,
    },
    request,
    response,
    test,
    expect,
    info: Object.freeze({ requestName: req.name, phase: input.phase, environment: input.environment }),
    execution: {
      skipRequest: function funnel_skip() {
        if (!before) throw new Error("skipRequest only works in a Before request script");
        out.skip = true;
      },
    },
    crypto: {
      hmacSha256: function funnel_hmac256(key, data, enc) { return __hmac("sha256", String(key), String(data), enc || "hex"); },
      hmacSha512: function funnel_hmac512(key, data, enc) { return __hmac("sha512", String(key), String(data), enc || "hex"); },
      sha256: function funnel_sha256(data, enc) { return __hash("sha256", String(data), enc || "hex"); },
      sha512: function funnel_sha512(data, enc) { return __hash("sha512", String(data), enc || "hex"); },
      base64Encode: function funnel_b64e(s) { return __b64(true, String(s)); },
      base64Decode: function funnel_b64d(s) { return __b64(false, String(s)); },
      randomUUID: function funnel_uuid() { return __uuid(); },
    },
  };
})();
"#;

#[derive(Default)]
pub struct QuickJsRunner;

impl ScriptRunner for QuickJsRunner {
    fn run(&self, phase: Phase, input: &ScriptInput) -> ScriptOutput {
        let (tx, rx) = std::sync::mpsc::channel();
        let input = input.clone();
        // shortcut: a script given up on keeps a core busy until Funnel quits,
        // use an engine that interrupts regular expressions if that bites.
        std::thread::spawn(move || {
            let _ = tx.send(run(phase, &input));
        });
        let result = rx.recv_timeout(GIVE_UP).unwrap_or_else(|e| {
            Err(match e {
                RecvTimeoutError::Timeout => too_long(),
                RecvTimeoutError::Disconnected => "The script engine stopped.".into(),
            })
        });
        result.unwrap_or_else(|message| ScriptOutput {
            error: Some(ScriptError { message, line: None }),
            ..Default::default()
        })
    }
}

fn run(phase: Phase, input: &ScriptInput) -> Result<ScriptOutput, String> {
    let rt = Runtime::new().map_err(|e| format!("Can't start the script engine: {e}"))?;
    rt.set_memory_limit(MEMORY_LIMIT);
    // Well under the UI thread's own stack (1 MB on Windows), so endless
    // recursion is a script error, not a crash.
    rt.set_max_stack_size(256 * 1024);
    let deadline = Instant::now() + TIME_LIMIT;
    let running = std::rc::Rc::new(std::cell::Cell::new(true));
    let limited = running.clone();
    rt.set_interrupt_handler(Some(Box::new(move || limited.get() && Instant::now() > deadline)));
    rt.set_host_promise_rejection_tracker(Some(Box::new(|ctx, promise, reason, handled| {
        if let Ok(f) = ctx.globals().get::<_, Function>("__rejected") {
            let _ = f.call::<_, ()>((promise, reason, handled));
        }
    })));
    let ctx = Context::full(&rt).map_err(|e| format!("Can't start the script engine: {e}"))?;
    let json = input_json(phase, input);
    ctx.with(|ctx| {
        let globals = ctx.globals();
        let js = |e: rquickjs::Error| e.to_string();
        globals.set("__input", json).map_err(js)?;
        globals
            .set(
                "__hmac",
                Function::new(ctx.clone(), |alg: String, key: String, data: String, enc: String| {
                    encode(&hmac(&alg, key.as_bytes(), data.as_bytes()), &enc)
                })
                .map_err(js)?,
            )
            .map_err(js)?;
        globals
            .set(
                "__hash",
                Function::new(ctx.clone(), |alg: String, data: String, enc: String| {
                    encode(&digest(&alg, data.as_bytes()), &enc)
                })
                .map_err(js)?,
            )
            .map_err(js)?;
        globals
            .set("__b64", Function::new(ctx.clone(), base64_text).map_err(js)?)
            .map_err(js)?;
        globals
            .set("__uuid", Function::new(ctx.clone(), uuid_v4).map_err(js)?)
            .map_err(js)?;
        globals
            .set(
                "__valid_name",
                Function::new(ctx.clone(), |name: String| {
                    funnel_domain::env_save::valid_variable(&name)
                })
                .map_err(js)?,
            )
            .map_err(js)?;
        globals
            .set(
                "__dynamic",
                Function::new(ctx.clone(), |name: String| funnel_domain::variables::dynamic(&name)).map_err(js)?,
            )
            .map_err(js)?;
        ctx.eval::<(), _>(PRELUDE).map_err(js)?;
        let error = ctx
            .eval::<(), _>(input.code.as_str())
            .and_then(|()| {
                // What comes after an `await` or in a `.then`.
                while Instant::now() <= deadline && ctx.execute_pending_job() {}
                ctx.eval::<(), _>("__finish()")
            })
            .catch(&ctx)
            .err()
            .map(|e| caught(e, deadline))
            .or_else(|| {
                (Instant::now() > deadline).then(|| ScriptError {
                    message: too_long(),
                    line: None,
                })
            });
        running.set(false);
        // Half an emoji (`text.slice(0, 4)`) is not valid JSON text.
        let raw: String = ctx
            .eval("JSON.stringify(__out, (k, v) => typeof v === 'string' ? v.toWellFormed() : v)")
            .map_err(js)?;
        let mut out = parse_out(&raw, &input.request)?;
        // A method Funnel can't send would go out as the old one, unsaid.
        let made_up = out
            .request
            .as_ref()
            .map(|r| &r.method)
            .filter(|m| **m != input.request.method && funnel_domain::HttpMethod::parse(m).is_none());
        out.error = error.or_else(|| {
            made_up.map(|m| ScriptError {
                message: format!(
                    "Error: {m} isn't a method Funnel sends. Use GET, POST, PUT, PATCH, DELETE, HEAD or OPTIONS."
                ),
                line: None,
            })
        });
        Ok(out)
    })
}

fn input_json(phase: Phase, i: &ScriptInput) -> String {
    let response = (phase == Phase::After)
        .then_some(i.response.as_ref())
        .flatten()
        .map(|r| {
            serde_json::json!({
                "status": r.status, "statusText": r.status_text, "body": r.body,
                "headers": r.headers, "time": r.time_ms, "size": r.size,
            })
        });
    serde_json::json!({
        "phase": phase.label(),
        "vars": i.vars,
        "globals": i.globals,
        "environment": i.environment,
        "request": {
            "name": i.request.name, "method": i.request.method, "url": i.request.url,
            "body": i.request.body, "headers": i.request.headers,
        },
        "response": response,
    })
    .to_string()
}

/// The request as the script left it: method, url, body, headers.
type SentBack = (String, String, String, Vec<(String, String)>);

fn parse_out(raw: &str, sent: &ScriptRequest) -> Result<ScriptOutput, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Out {
        sets: Vec<(String, String)>,
        global_sets: Vec<(String, String)>,
        local_sets: Vec<(String, String)>,
        logs: Vec<String>,
        tests: Vec<(String, String, String, String)>,
        empty: Vec<String>,
        skip: bool,
        request: Option<SentBack>,
    }
    let o: Out = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let request = o
        .request
        .map(|(method, url, body, headers)| ScriptRequest {
            name: sent.name.clone(),
            method,
            url,
            body,
            headers,
        })
        .filter(|r| r != sent);
    Ok(ScriptOutput {
        sets: o.sets,
        global_sets: o.global_sets,
        local_sets: o.local_sets,
        logs: o.logs,
        tests: o
            .tests
            .into_iter()
            .map(|(name, result, message, stack)| ScriptTest {
                name,
                passed: result != "fail",
                message: match (result.as_str(), user_line(&stack)) {
                    ("skip", _) => "skipped".into(),
                    ("fail", Some(line)) => format!("{message} (line {line})"),
                    _ => message,
                },
            })
            .collect(),
        error: None,
        empty_reads: o.empty,
        request,
        skip: o.skip,
    })
}

fn too_long() -> String {
    format!("Stopped: the script ran longer than {} s.", TIME_LIMIT.as_secs())
}

fn caught(e: CaughtError<'_>, deadline: Instant) -> ScriptError {
    if Instant::now() > deadline {
        return ScriptError {
            message: too_long(),
            line: None,
        };
    }
    match e {
        CaughtError::Exception(ex) => {
            let name = ex.get::<_, String>("name").unwrap_or_else(|_| "Error".into());
            ScriptError {
                message: format!("{name}: {}", ex.message().unwrap_or_default()),
                line: ex.stack().as_deref().and_then(user_line),
            }
        }
        CaughtError::Value(v) => ScriptError {
            message: format!("Error: {}", value_text(&v)),
            line: None,
        },
        CaughtError::Error(e) => ScriptError {
            message: e.to_string(),
            line: None,
        },
    }
}

fn value_text(v: &rquickjs::Value<'_>) -> String {
    v.as_string()
        .and_then(|s| s.to_string().ok())
        .or_else(|| v.as_number().map(|n| n.to_string()))
        .unwrap_or_else(|| format!("{:?}", v.type_of()))
}

/// The line of the first stack frame in the user's script, past the
/// `funnel_…` API functions: `    at <eval> (eval_script:4:12)`.
fn user_line(stack: &str) -> Option<u32> {
    stack
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("at ") && !l.starts_with("at funnel_") && !l.contains("(native)"))
        .find_map(|l| {
            let inner = l.rsplit_once('(')?.1.trim_end_matches(')');
            inner.split(':').nth(1)?.parse().ok()
        })
}

fn digest(alg: &str, data: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256, Sha512};
    match alg {
        "sha512" => Sha512::digest(data).to_vec(),
        _ => Sha256::digest(data).to_vec(),
    }
}

/// HMAC (RFC 2104) on SHA-256 or SHA-512, on the `sha2` already used here.
fn hmac(alg: &str, key: &[u8], data: &[u8]) -> Vec<u8> {
    let block = if alg == "sha512" { 128 } else { 64 };
    let mut k = if key.len() > block {
        digest(alg, key)
    } else {
        key.to_vec()
    };
    k.resize(block, 0);
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let inner = digest(alg, &[pad(0x36), data.to_vec()].concat());
    digest(alg, &[pad(0x5c), inner].concat())
}

fn encode(bytes: &[u8], enc: &str) -> String {
    use base64::Engine;
    match enc {
        "base64" => base64::engine::general_purpose::STANDARD.encode(bytes),
        _ => bytes.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

fn base64_text(encode_it: bool, s: String) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    if encode_it {
        b64.encode(s.as_bytes())
    } else {
        b64.decode(s.trim())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }
}

fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::getrandom(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::script::ScriptResponse;

    fn input(code: &str) -> ScriptInput {
        ScriptInput {
            code: code.into(),
            vars: vec![
                ("client_id".into(), "abc".into()),
                ("client_secret".into(), String::new()),
                ("timeout".into(), "30s".into()),
            ],
            globals: vec![("timeout".into(), "30s".into())],
            environment: "Testing".into(),
            request: ScriptRequest {
                name: "Login".into(),
                method: "POST".into(),
                url: "{{api}}/token".into(),
                body: "{\"id\":\"{{client_id}}\"}".into(),
                headers: vec![("Accept".into(), "application/json".into())],
            },
            response: Some(ScriptResponse {
                status: 200,
                status_text: "OK".into(),
                body: r#"{"data":{"access_token":"t-1","items":[1,2]}}"#.into(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                time_ms: 42.0,
                size: 48,
            }),
        }
    }

    #[test]
    fn env_get_and_set_and_logs() {
        let out = QuickJsRunner.run(
            Phase::Before,
            &input("funnel.env.set('timestamp', 1700); console.log('id', funnel.env.get('client_id'), {a: 1});"),
        );
        assert_eq!(out.error, None);
        assert_eq!(out.sets, [("timestamp".to_string(), "1700".to_string())]);
        assert_eq!(out.logs, ["id abc {\"a\":1}"]);
        assert_eq!(out.request, None, "untouched request: nothing to change");
    }

    #[test]
    fn a_throw_reports_its_line_and_the_empty_variable() {
        let code = "const t = Date.now();\nconst s = funnel.env.get('client_secret');\nif (!s) {\n  throw new Error('client_secret is empty');\n}";
        let out = QuickJsRunner.run(Phase::Before, &input(code));
        let e = out.error.unwrap();
        assert_eq!(e.message, "Error: client_secret is empty");
        assert_eq!(e.line, Some(4));
        assert_eq!(out.empty_reads, ["client_secret"]);
    }

    #[test]
    fn a_before_script_can_change_the_request_like_postman() {
        let code = "const sig = funnel.crypto.hmacSha256('k', funnel.variables.replaceIn(funnel.request.body));\n\
                    funnel.request.headers.upsert({key: 'X-Signature', value: sig});\n\
                    funnel.request.headers.add('X-Trace: 1');\n\
                    funnel.request.headers.remove('accept');\n\
                    funnel.request.url = funnel.request.url + '?v=2';\n\
                    funnel.variables.set('nonce', 'n-1');";
        let out = QuickJsRunner.run(Phase::Before, &input(code));
        assert_eq!(out.error, None);
        let r = out.request.unwrap();
        assert_eq!(r.url, "{{api}}/token?v=2");
        assert_eq!(r.headers[0].0, "X-Signature");
        assert_eq!(r.headers[0].1, hex(&hmac("sha256", b"k", b"{\"id\":\"abc\"}")));
        assert_eq!(r.headers[1], ("X-Trace".to_string(), "1".to_string()));
        assert_eq!(r.headers.len(), 2, "Accept removed (any case)");
        assert_eq!(out.local_sets, [("nonce".to_string(), "n-1".to_string())]);
        assert!(out.sets.is_empty(), "variables.set is for this send only");
    }

    fn hex(b: &[u8]) -> String {
        encode(b, "hex")
    }

    #[test]
    fn what_a_variable_or_a_request_cant_hold_is_an_error_in_plain_words() {
        for (code, says) in [
            ("funnel.env.set('f', function () {})", "got a function"),
            ("funnel.env.set('u', undefined)", "got undefined"),
            ("funnel.globals.set('o', {a: 1})", "got an object"),
            ("funnel.variables.set('n', null)", "got null"),
            ("funnel.env.set('a b', 'x')", "letters, digits"),
            ("funnel.request.method = 'PURGE'", "PURGE isn't a method"),
        ] {
            let out = QuickJsRunner.run(Phase::Before, &input(code));
            let error = out.error.unwrap_or_else(|| panic!("{code}: no error"));
            assert!(error.message.contains(says), "{code}: {}", error.message);
            assert!(out.sets.is_empty() && out.global_sets.is_empty() && out.local_sets.is_empty());
        }
        // Numbers and true/false are kept as their text; a method in small letters is one.
        let out = QuickJsRunner.run(
            Phase::Before,
            &input("funnel.env.set('n', 1.5); funnel.env.set('b', false); funnel.request.method = 'delete';"),
        );
        assert_eq!(out.error, None);
        assert_eq!(out.sets, [("n".into(), "1.5".into()), ("b".into(), "false".into())]);
    }

    #[test]
    fn odd_values_dont_lose_the_rest_of_the_output() {
        let code = "const o = {}; o.self = o; console.log(o, 'after');
                    console.log(typeof funnel.env.get('constructor'), funnel.env.has('toString'), funnel.globals.get('valueOf'));
                    funnel.test('thrown', () => { throw {message: 404}; }); funnel.test('ok', () => {});";
        let out = QuickJsRunner.run(Phase::After, &input(code));
        assert_eq!(out.error, None);
        assert_eq!(out.logs, ["[object Object] after", "undefined false undefined"]);
        assert_eq!(out.tests[0].message, "404");
        assert!(!out.tests[0].passed && out.tests[1].passed);
    }

    #[test]
    fn after_response_tests_with_expect_and_response_assertions() {
        let code = "const b = funnel.response.json();\n\
                    funnel.env.set('token', b.data.access_token);\n\
                    funnel.test('ok', () => { funnel.response.to.have.status(200); funnel.response.to.be.ok; });\n\
                    funnel.test('items', () => { funnel.expect(b.data.items).to.have.lengthOf(2).and.to.include(2); });\n\
                    funnel.test('deep', () => { funnel.expect(b.data).to.have.property('access_token', 't-1'); });\n\
                    funnel.test('fails', () => {\n  funnel.expect(funnel.response.code).to.equal(201);\n});\n\
                    funnel.test('not', () => { funnel.expect('abc').to.not.be.empty; funnel.expect(1).to.be.a('number'); });\n\
                    funnel.test.skip('later', () => {});\n\
                    console.log(funnel.response.headers.get('content-type'), funnel.response.responseTime, funnel.info.environment);";
        let out = QuickJsRunner.run(Phase::After, &input(code));
        assert_eq!(out.error, None);
        assert_eq!(out.sets, [("token".to_string(), "t-1".to_string())]);
        let results: Vec<_> = out.tests.iter().map(|t| (t.name.as_str(), t.passed)).collect();
        assert_eq!(
            results,
            [
                ("ok", true),
                ("items", true),
                ("deep", true),
                ("fails", false),
                ("not", true),
                ("later", true)
            ]
        );
        assert_eq!(out.tests[3].message, "expected 200 to equal 201 (line 7)");
        assert_eq!(out.tests[5].message, "skipped");
        assert_eq!(out.logs, ["application/json 42 Testing"]);
    }

    #[test]
    fn replace_in_makes_up_values_as_a_send_does_and_a_variable_needs_a_name() {
        let out = QuickJsRunner.run(
            Phase::Before,
            &input(
                "console.log(funnel.variables.replaceIn('{{$randomInt 5 5}}/{{ $randomInt 7 7 }}/{{client_id}}/{{$randomInt x}}/{{nope}}'));\
                 const n = Number(funnel.env.replaceIn('{{$randomInt 10 20}}')); console.log(n >= 10 && n <= 20);",
            ),
        );
        assert_eq!(out.logs, ["5/7/abc/{{$randomInt x}}/{{nope}}", "true"]);
        assert_eq!(out.error, None);
        for code in [
            "funnel.env.set('', 'x')",
            "funnel.globals.set('  ', 'x')",
            "funnel.variables.set('a{{b}}', 'x')",
        ] {
            let out = QuickJsRunner.run(Phase::Before, &input(code));
            assert!(
                out.error.as_ref().is_some_and(|e| e.message.contains("needs a name")),
                "{code}: {:?}",
                out.error
            );
            assert!(out.sets.is_empty() && out.global_sets.is_empty() && out.local_sets.is_empty());
        }
    }

    #[test]
    fn globals_and_skip_request() {
        let out = QuickJsRunner.run(
            Phase::Before,
            &input("console.log(funnel.globals.get('timeout')); funnel.globals.set('region', 'id'); funnel.execution.skipRequest();"),
        );
        assert_eq!(out.logs, ["30s"]);
        assert_eq!(out.global_sets, [("region".to_string(), "id".to_string())]);
        assert!(out.skip);
    }

    #[test]
    fn no_response_before_the_request_and_no_changes_after_it() {
        let out = QuickJsRunner.run(Phase::Before, &input("console.log(typeof funnel.response)"));
        assert_eq!(out.logs, ["undefined"]);
        // After the response the request can't change any more.
        let out = QuickJsRunner.run(Phase::After, &input("funnel.request.url = 'x';"));
        assert!(out.request.is_none());
        assert_eq!(out.error.unwrap().message, "TypeError: 'url' is read-only");
        let out = QuickJsRunner.run(Phase::After, &input("funnel.execution.skipRequest();"));
        assert!(out.error.unwrap().message.contains("skipRequest only works"));
    }

    #[test]
    fn an_endless_loop_is_stopped() {
        let t = Instant::now();
        let out = QuickJsRunner.run(Phase::Before, &input("while (true) {}"));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(out.error.unwrap().message.starts_with("Stopped"));
    }

    /// What Chai and Postman say about each line, for a 200 with
    /// `{"data":{"access_token":"t-1","items":[1,2]}}`.
    #[test]
    fn assertions_pass_and_fail_as_in_postman() {
        let lines = [
            (false, "expect(1).to.be.ture"),
            (false, "expect(5).to.be.NaN"),
            (true, "expect(NaN).to.be.NaN"),
            (false, "expect({a:1,b:2}).to.have.keys('a')"),
            (true, "expect({a:1,b:2}).to.have.keys('a','b')"),
            (true, "expect({a:1,b:2}).to.have.all.keys(['b','a'])"),
            (true, "expect({a:1,b:2}).to.include.keys('a')"),
            (true, "expect({a:1,b:2}).to.have.any.keys('a','z')"),
            (false, "expect({a:1,b:2}).to.not.have.any.keys('a','z')"),
            (false, "expect(null).to.be.below(5)"),
            (false, "expect('10').to.be.above(5)"),
            (false, "expect(undefined).to.not.be.above(5)"),
            (true, "expect(5).to.be.within(5, 6)"),
            (false, "expect(null).to.be.empty"),
            (false, "expect(5).to.not.be.empty"),
            (true, "expect({}).to.be.empty"),
            (true, "expect([1]).to.be.an('array').that.is.not.empty"),
            (false, "expect(undefined).to.not.include('x')"),
            (true, "expect([{a:1}]).to.deep.include({a:1})"),
            (true, "expect({a:1}).to.have.property('a').that.equals(1)"),
            (false, "expect({a:1}).to.have.property('a').that.equals(2)"),
            (true, "expect({a:[1,2]}).to.have.property('a').with.lengthOf(2)"),
            (true, "expect({a:1}).to.not.have.property('b')"),
            (true, "expect({a:{b:[7]}}).to.have.nested.property('a.b[0]', 7)"),
            (false, "expect({a:{b:1}}).to.have.nested.property('a.c')"),
            (true, "expect([1,2,3]).to.have.members([3,1,2])"),
            (false, "expect([1,2,2]).to.have.members([1,2])"),
            (true, "expect([1,2,3]).to.include.members([3])"),
            (true, "expect([1,2]).to.have.lengthOf.above(1)"),
            (false, "expect([1,2]).to.have.lengthOf.at.least(3)"),
            (true, "expect('abc').to.have.length(3)"),
            (true, "expect(1.05).to.be.closeTo(1, 0.1)"),
            (true, "expect('abc').to.have.string('b')"),
            (
                true,
                "expect(() => { throw new TypeError('bad x') }).to.throw(TypeError, 'bad')",
            ),
            (false, "expect(() => 1).to.throw()"),
            (true, "expect(5).to.satisfy(n => n > 1)"),
            (true, "expect([]).to.be.an.instanceof(Array)"),
            (true, "expect(new Date()).to.be.a('date')"),
            (true, "expect(new Date(5)).to.eql(new Date(5))"),
            (false, "expect(new Date(5)).to.eql(new Date(6))"),
            (true, "expect({a:NaN}).to.eql({a:NaN})"),
            (false, "expect([]).to.eql({})"),
            (false, "expect.fail('no')"),
            (true, "response.to.have.status(200)"),
            (true, "response.to.have.status('OK')"),
            (false, "response.to.have.status(201)"),
            (true, "response.to.not.have.status(500)"),
            (false, "response.to.not.be.ok"),
            (true, "response.to.be.success"),
            (true, "response.to.be.json"),
            (false, "response.to.be.error"),
            (true, "response.to.not.be.error"),
            (false, "response.to.be.notFound"),
            (false, "response.to.be.fine"),
            (true, "response.to.have.jsonBody('data.items[1]', 2)"),
            (false, "response.to.have.jsonBody('data.items[1]', 3)"),
            (true, "response.to.have.jsonBody('data.items')"),
            (true, "response.to.not.have.jsonBody('data.none')"),
            (true, "response.to.have.header('content-type', 'application/json')"),
            (false, "response.to.have.header('X-None')"),
            (true, "response.to.not.have.header('X-None')"),
            (true, "response.to.have.body(/access_token/)"),
        ];
        for (passes, line) in lines {
            let code = format!("const {{ expect, response }} = funnel; funnel.test('t', () => {{ {line} }})");
            let out = QuickJsRunner.run(Phase::After, &input(&code));
            assert_eq!(out.error, None, "{line}");
            assert_eq!(out.tests[0].passed, passes, "{line}: {}", out.tests[0].message);
        }
        let one = |line: &str| {
            let code = format!("funnel.test('t', () => {{\n{line} }})");
            QuickJsRunner.run(Phase::After, &input(&code)).tests[0].message.clone()
        };
        assert_eq!(one("funnel.expect(1).to.be.ture"), "expect() has no \"ture\" (line 2)");
        assert_eq!(
            one("funnel.expect([1]).to.have.lengthOf.above(1)"),
            "expected [1] to have a length above 1 (line 2)"
        );
    }

    #[test]
    fn a_runaway_regular_expression_is_stopped() {
        let code = r"/^([a-zA-Z0-9]+\s?)+$/.test('a'.repeat(60) + '!')";
        let out = QuickJsRunner.run(Phase::Before, &input(code));
        assert!(out.error.unwrap().message.starts_with("Stopped"));
    }

    #[test]
    fn what_follows_an_await_runs_and_its_failure_is_told() {
        let after = |code: &str| QuickJsRunner.run(Phase::After, &input(code));
        let out = after(
            "funnel.test('ok', async () => { await null; funnel.env.set('a', 'b'); });
             funnel.test('throws', async () => { throw new Error('no'); });
             funnel.test('later', async () => { await null; funnel.expect(1).to.equal(2); });
             funnel.test('stuck', () => new Promise(() => {}));",
        );
        assert_eq!(out.error, None);
        assert_eq!(
            out.tests.iter().map(|t| t.passed).collect::<Vec<_>>(),
            [true, false, false, false]
        );
        assert_eq!(out.tests[2].message, "expected 1 to equal 2 (line 3)");
        assert_eq!(out.sets, [("a".to_string(), "b".to_string())]);

        let out = after("(async () => { await null;\n throw new Error('lost'); })()");
        let error = out.error.unwrap();
        assert_eq!((error.message.as_str(), error.line), ("Error: lost", Some(2)));
        assert_eq!(after("Promise.reject(1).catch(() => {})").error, None);

        let out = after("const again = () => { Promise.resolve().then(again); }; again()");
        assert!(out.error.unwrap().message.starts_with("Stopped"));

        let request = |code: &str| QuickJsRunner.run(Phase::Before, &input(code)).request;
        let sent = request("(async () => { await null; funnel.request.url = 'x'; })()");
        assert_eq!(sent.unwrap().url, "x");
    }

    #[test]
    fn half_an_emoji_is_shown_not_an_error() {
        let out = QuickJsRunner.run(Phase::Before, &input("console.log('hi 😀'.slice(0, 4))"));
        assert_eq!((out.error, out.logs), (None, vec!["hi \u{fffd}".to_string()]));
    }

    #[test]
    fn endless_recursion_is_an_error_on_a_small_stack() {
        // Windows gives the UI thread 1 MB; the script must fail, not overflow it.
        let out = std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| QuickJsRunner.run(Phase::Before, &input("function f() { return f(); } f();")))
            .unwrap()
            .join()
            .unwrap();
        assert!(out.error.is_some());
    }

    #[test]
    fn a_syntax_error_says_so() {
        let out = QuickJsRunner.run(Phase::Before, &input("funnel.env.set('a', ;"));
        assert!(out.error.unwrap().message.starts_with("SyntaxError"));
    }

    #[test]
    fn crypto_matches_known_values() {
        // RFC 4231 test case 2.
        assert_eq!(
            hex(&hmac("sha256", b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(&hmac("sha512", b"Jefe", b"what do ya want for nothing?")),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );
        let out = QuickJsRunner.run(
            Phase::Before,
            &input("console.log(funnel.crypto.sha256('abc'), funnel.crypto.base64Encode('hi'), funnel.crypto.base64Decode('aGk='), funnel.crypto.hmacSha256('Jefe', 'what do ya want for nothing?', 'base64'), funnel.crypto.randomUUID().length)"),
        );
        assert_eq!(
            out.logs,
            ["ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad aGk= hi W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM= 36"]
        );
    }
}
