//! Real scripts through the real Go toolchain. Skipped where Go is missing.

use funnel_application::ports::{ScriptInput, ScriptOutput, ScriptRequest, ScriptRunner};
use funnel_domain::{Response, ResponseStatus, ScriptStage, Timing};
use funnel_infrastructure::GoScriptRunner;

fn input(stage: ScriptStage, code: &str) -> ScriptInput {
    let post = stage == ScriptStage::PostResponse;
    ScriptInput {
        stage,
        code: code.into(),
        request_name: "Login".into(),
        variables: vec![("user".into(), "ana".into()), ("host".into(), "api.test".into())],
        request: ScriptRequest {
            method: "POST".into(),
            url: "https://{{host}}/login".into(),
            headers: vec![("X-Old".into(), "1".into())],
            body: r#"{"u":"{{user}}"}"#.into(),
        },
        response: post.then(|| Response {
            status: ResponseStatus::Http {
                code: 201,
                reason: "Created".into(),
            },
            headers: vec![("X-Trace".into(), "t-1".into())],
            trailers: Vec::new(),
            body: r#"{"data":{"id":12345678901234567,"tokens":["a","b"]}}"#.into(),
            size_bytes: 0,
            truncated: false,
            timing: Timing {
                total_ms: 42.0,
                phases: Vec::new(),
            },
        }),
    }
}

/// One runner for all the checks, so they share a folder; `None` without Go.
fn runner() -> Option<(tempfile::TempDir, GoScriptRunner)> {
    let dir = tempfile::tempdir().unwrap();
    let runner = GoScriptRunner::new(dir.path());
    if runner.toolchain().is_none() {
        eprintln!("Go isn't installed: skipped");
        return None;
    }
    Some((dir, runner))
}

async fn run(runner: &GoScriptRunner, stage: ScriptStage, code: &str) -> ScriptOutput {
    runner.run(input(stage, code)).await
}

#[tokio::test]
async fn a_pre_request_script_changes_the_request_and_variables() {
    let Some((_dir, runner)) = runner() else { return };
    let code = r#"
id := pm.UUID()
pm.Environment.Set("request_id", id)
pm.Variables.Set("page", 2)
pm.Request.Headers.Upsert("x-old", "2")
pm.Request.Headers.Add("X-Id", id)
mac := hmac.New(sha256.New, []byte("key"))
mac.Write([]byte(pm.Variables.ReplaceIn(pm.Request.Body)))
pm.Request.Headers.Add("X-Sign", hex.EncodeToString(mac.Sum(nil)))
pm.Request.Body = strings.Replace(pm.Request.Body, "u", "user", 1)
fmt.Println("hello", pm.Environment.Get("user"), pm.Request.Name)
"#;
    let out = run(&runner, ScriptStage::PreRequest, code).await;
    assert_eq!(out.run.error, None);
    assert_eq!(out.run.console, "hello ana Login\n");
    let (name, id) = &out.environment[0];
    assert_eq!((name.as_str(), id.len(), &id[14..15]), ("request_id", 36, "4"));
    assert_eq!(out.variables, [("page".to_string(), "2".to_string())]);
    let headers: Vec<&str> = out.request.headers.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(headers, ["x-old", "X-Id", "X-Sign"]);
    assert_eq!(out.request.headers[2].1.len(), 64);
    assert_eq!(out.request.body, r#"{"user":"{{user}}"}"#);
    assert_eq!(out.request.url, "https://{{host}}/login");
}

#[tokio::test]
async fn a_post_response_script_tests_the_response() {
    let Some((_dir, runner)) = runner() else { return };
    let code = r#"
pm.Test("created", func(t *pm.T) { t.Equal(201, pm.Response.Code) })
pm.Test("wrong", func(t *pm.T) { t.Equal("c", pm.Response.Get("data.tokens[1]")) })
pm.Test("json", func(t *pm.T) {
	var body struct{ Data struct{ Tokens []string } }
	t.NoError(pm.Response.JSON(&body))
	t.Equal(2, len(body.Data.Tokens))
	t.Equal(2.0, len(body.Data.Tokens))
	t.Equal("t-1", pm.Response.Headers.Get("x-trace"))
	t.True(pm.Response.Time < time.Second, "slow")
})
pm.Test("panics", func(t *pm.T) { var m map[string]int; m["a"] = 1 })
pm.Environment.Set("id", pm.Response.Get("data.id"))
"#;
    let out = run(&runner, ScriptStage::PostResponse, code).await;
    assert_eq!(out.run.error, None);
    let errors: Vec<Option<&str>> = out.run.tests.iter().map(|t| t.error.as_deref()).collect();
    assert_eq!(
        errors,
        [
            None,
            Some(r#"expected "c", got "b""#),
            None,
            Some("line 12: assignment to entry in nil map")
        ]
    );
    // A long number is kept as it is.
    assert_eq!(out.environment, [("id".to_string(), "12345678901234567".to_string())]);
}

#[tokio::test]
async fn what_goes_wrong_is_explained() {
    let Some((_dir, runner)) = runner() else { return };
    let pre = ScriptStage::PreRequest;
    let error = |out: ScriptOutput| out.run.error.unwrap_or_default();
    assert_eq!(error(run(&runner, pre, "\nnope()").await), "line 2: undefined: nope");
    assert_eq!(
        error(run(&runner, pre, "x := 0\nfmt.Println(1 / x)").await),
        "line 2: runtime error: integer divide by zero"
    );
    let external = error(run(&runner, pre, "import \"github.com/google/uuid\"\nuuid.New()").await);
    assert!(external.contains("standard library"), "{external}");
    let ended = run(&runner, pre, "fmt.Println(\"bye\")\nos.Exit(3)").await;
    assert_eq!(ended.run.console, "bye\n");
    assert!(error(ended).contains("before it finished"));
}

#[tokio::test]
async fn a_script_is_built_once_and_endless_output_is_cut() {
    let Some((dir, runner)) = runner() else { return };
    let code = "for i := 0; i < 200000; i++ { fmt.Println(\"line\", i) }";
    for _ in 0..2 {
        let out = run(&runner, ScriptStage::PreRequest, code).await;
        assert_eq!(out.run.error, None);
        assert!(out.run.console.len() < 70_000);
    }
    assert_eq!(std::fs::read_dir(dir.path().join("scripts")).unwrap().count(), 1);
}

#[test]
fn approval_is_remembered_for_exactly_that_text() {
    let dir = tempfile::tempdir().unwrap();
    let runner = GoScriptRunner::new(dir.path());
    assert!(!runner.is_trusted("a"));
    runner.trust("a");
    let again = GoScriptRunner::new(dir.path());
    assert!(again.is_trusted("a"));
    assert!(!again.is_trusted("a "));
}
