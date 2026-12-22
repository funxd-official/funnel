use funnel_save_response::{model::*, store};
fn main() {
    let dir = std::env::temp_dir().join("funnel-yaml-demo");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let rf = dir.join("create-session.yaml");
    let ex = store::save_as_example(
        &rf,
        RequestSnapshot::Rest {
            method: "POST".into(),
            url: "{{api}}/v2/sessions?remember=true".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Bearer {{token}}".into()),
            ],
            body: Some("{\n  \"email\": \"imam@example.com\"\n}".into()),
        },
        ResponseSnapshot::Rest {
            status: 201,
            headers: vec![("content-type".into(), "application/json".into())],
            body: "{\n  \"token\": \"eyJhbGciOiJFZERTQSJ9…\",\n  \"expires_in\": 3600\n}".into(),
        },
    )
    .unwrap();
    let p = store::examples_dir(&rf).join(format!("{}.yaml", ex.id));
    println!("{}", std::fs::read_to_string(p).unwrap());
}
