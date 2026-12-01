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
  const vars = Object.fromEntries(input.vars);
  const globals = Object.fromEntries(input.globals);
  const local = {};
  const out = { sets: [], globalSets: [], localSets: [], logs: [], tests: [], empty: [], skip: false, request: null };
  globalThis.__out = out;
  const own = Object.prototype.hasOwnProperty;
  const text = function funnel_text(v) {
    return typeof v === "string" ? v : v === undefined ? "undefined" : JSON.stringify(v);
  };
  const show = function funnel_show(v) {
    try { const s = JSON.stringify(v); return s === undefined ? String(v) : s; } catch (e) { return String(v); }
  };
  const log = function funnel_log(...a) { out.logs.push(a.map(text).join(" ")); };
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
  const replaceIn = function funnel_replace_in(s) {
    return String(s).replace(/\{\{\s*([^{}]+?)\s*\}\}/g, function funnel_sub(m, n) {
      const v = read(n);
      return v === undefined ? m : v;
    });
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

  // expect(): the usual Chai chains.
  const deepEqual = function funnel_deep_equal(a, b) {
    if (a === b) return true;
    if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    const ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    return ka.every(function funnel_key(k) { return own.call(b, k) && deepEqual(a[k], b[k]); });
  };
  const typeName = function funnel_type(v) {
    return v === null ? "null" : Array.isArray(v) ? "array" : typeof v;
  };
  const expect = function funnel_expect(actual, note) {
    let negate = false, deep = false;
    const chain = {};
    const check = function funnel_check(ok, what) {
      if (Boolean(ok) === negate) {
        const msg = "expected " + show(actual) + (negate ? " not " : " ") + what;
        throw new Error(note ? note + ": " + msg : msg);
      }
      return chain;
    };
    const word = function funnel_word(name, get) { Object.defineProperty(chain, name, { get }); };
    ["to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "does"]
      .forEach(function funnel_link(w) { word(w, function funnel_self() { return chain; }); });
    word("not", function funnel_not() { negate = !negate; return chain; });
    word("deep", function funnel_deep() { deep = true; return chain; });
    word("ok", function funnel_ok() { return check(actual, "to be truthy"); });
    word("true", function funnel_true() { return check(actual === true, "to be true"); });
    word("false", function funnel_false() { return check(actual === false, "to be false"); });
    word("null", function funnel_null() { return check(actual === null, "to be null"); });
    word("undefined", function funnel_undefined() { return check(actual === undefined, "to be undefined"); });
    word("exist", function funnel_exist() { return check(actual !== null && actual !== undefined, "to exist"); });
    word("empty", function funnel_empty() {
      const n = typeof actual === "string" || Array.isArray(actual) ? actual.length
        : actual && typeof actual === "object" ? Object.keys(actual).length : 0;
      return check(n === 0, "to be empty");
    });
    const equal = function funnel_equal(v) {
      return check(deep ? deepEqual(actual, v) : actual === v, "to " + (deep ? "deeply " : "") + "equal " + show(v));
    };
    const a = function funnel_a(t) { return check(typeName(actual) === String(t).toLowerCase(), "to be a " + t); };
    const include = function funnel_include(v) {
      let ok;
      if (typeof actual === "string") ok = actual.includes(v);
      else if (Array.isArray(actual)) ok = actual.some(function funnel_has(x) { return deepEqual(x, v); });
      else if (actual && typeof actual === "object" && v && typeof v === "object")
        ok = Object.keys(v).every(function funnel_sub_has(k) { return deepEqual(actual[k], v[k]); });
      else ok = false;
      return check(ok, "to include " + show(v));
    };
    const above = function funnel_above(n) { return check(actual > n, "to be above " + n); };
    const below = function funnel_below(n) { return check(actual < n, "to be below " + n); };
    const least = function funnel_least(n) { return check(actual >= n, "to be at least " + n); };
    const most = function funnel_most(n) { return check(actual <= n, "to be at most " + n); };
    Object.assign(chain, {
      equal, equals: equal, eq: equal,
      eql: function funnel_eql(v) { return check(deepEqual(actual, v), "to deeply equal " + show(v)); },
      a, an: a,
      include, includes: include, contain: include, contains: include,
      above, gt: above, greaterThan: above,
      below, lt: below, lessThan: below,
      least, gte: least, most, lte: most,
      within: function funnel_within(lo, hi) { return check(actual >= lo && actual <= hi, "to be within " + lo + ".." + hi); },
      property: function funnel_property(name, ...value) {
        const has = actual !== null && actual !== undefined && name in Object(actual);
        if (value.length === 0) return check(has, "to have property " + show(name));
        return check(has && deepEqual(actual[name], value[0]), "to have property " + show(name) + " of " + show(value[0]));
      },
      lengthOf: function funnel_length(n) { return check(actual != null && actual.length === n, "to have length " + n); },
      match: function funnel_match(re) { return check(new RegExp(re).test(String(actual)), "to match " + String(re)); },
      oneOf: function funnel_one_of(list) { return check(list.some(function funnel_is(x) { return deepEqual(x, actual); }), "to be one of " + show(list)); },
      keys: function funnel_keys(...k) {
        const ks = Array.isArray(k[0]) ? k[0] : k;
        return check(actual && ks.every(function funnel_k(x) { return own.call(actual, x); }), "to have keys " + show(ks));
      },
    });
    return chain;
  };

  const res = input.response;
  let response;
  if (res) {
    const resHeaders = headerList(res.headers, false).api;
    const status = function funnel_status(code) {
      if (res.status !== code) throw new Error("expected response to have status " + code + " but got " + res.status);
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
      to: {
        have: {
          status,
          header: function funnel_rheader(k, v) {
            if (!resHeaders.has(k)) throw new Error("expected response to have header " + k);
            if (v !== undefined && resHeaders.get(k) !== String(v))
              throw new Error("expected header " + k + " to be " + show(v) + " but got " + show(resHeaders.get(k)));
          },
          body: function funnel_rbody(s) {
            if (res.body !== String(s)) throw new Error("expected the response body to be " + show(s));
          },
          jsonBody: function funnel_rjson(path) {
            let v;
            try { v = JSON.parse(res.body); } catch (e) { throw new Error("expected a JSON body"); }
            if (path !== undefined && String(path).split(".").reduce(function funnel_dig(o, k) { return o == null ? o : o[k]; }, v) === undefined)
              throw new Error("expected the JSON body to have " + path);
          },
        },
        be: {},
      },
    };
    Object.defineProperty(response.to.be, "ok", {
      get: function funnel_rok() {
        if (!(res.status >= 200 && res.status < 300) && res.status !== 0)
          throw new Error("expected response to be ok but got " + res.status);
        return true;
      },
    });
  }

  const test = function funnel_test(name, fn) {
    const result = [String(name), "fail", "the test never finished", ""];
    out.tests.push(result);
    const pass = function funnel_pass() { result[1] = "pass"; result[2] = ""; };
    const fail = function funnel_fail(e) {
      result[2] = e && e.message ? e.message : String(e);
      result[3] = (e && e.stack) || "";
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
        name = String(name);
        value = text(value);
        vars[name] = value;
        out.sets.push([name, value]);
      },
      replaceIn,
    },
    globals: {
      get: function funnel_gget(n) { const v = globals[String(n)]; return v === "" ? undefined : v; },
      has: function funnel_ghas(n) { return own.call(globals, String(n)) && globals[String(n)] !== ""; },
      set: function funnel_gset(name, value) {
        name = String(name);
        value = text(value);
        globals[name] = value;
        if (!own.call(vars, name) || vars[name] === "") vars[name] = value;
        out.globalSets.push([name, value]);
      },
    },
    variables: {
      get: read,
      has: function funnel_vhas(n) { return read(n) !== undefined; },
      set: function funnel_vset(name, value) {
        name = String(name);
        local[name] = text(value);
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
        out.error = error;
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
