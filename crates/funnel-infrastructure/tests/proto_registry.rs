use funnel_application::ports::ProtoRegistry;
use funnel_infrastructure::ProtoxRegistry;
use std::path::PathBuf;

const ORDERS: &str = r#"syntax = "proto3";
package orders.v1;

service OrderService {
  rpc CreateOrder(CreateOrderRequest) returns (Order);
  rpc WatchOrders(CreateOrderRequest) returns (stream Order);
}

message Item {
  string sku = 1;
  int32 qty = 2;
}

message CreateOrderRequest {
  string customer_id = 1;
  repeated Item items = 2;
  Currency currency = 3;
}

enum Currency {
  EUR = 0;
  USD = 1;
}

message Order {
  string order_id = 1;
}
"#;

fn write_proto() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("funnel-proto-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("orders.proto");
    std::fs::write(&path, ORDERS).unwrap();
    path
}

#[test]
fn loads_services_examples_and_validates() {
    let files = vec![write_proto()];
    let registry = ProtoxRegistry::new();

    let schema = registry.load(&files).unwrap();
    assert_eq!(schema.services.len(), 1);
    let svc = &schema.services[0];
    assert_eq!(
        (svc.file.as_str(), svc.full_name.as_str()),
        ("orders.proto", "orders.v1.OrderService")
    );
    assert!(svc.methods[1].server_streaming);

    let example = registry
        .example_message(&files, "orders.v1.OrderService", "CreateOrder")
        .unwrap();
    assert!(example.contains("\"customer_id\""));
    assert!(example.contains("\"EUR\""));

    // Funnel adds no rules of its own: whatever proto-JSON accepts is sent
    // ("1" is a valid int32 in proto-JSON).
    let quoted = "{\n  \"customer_id\": \"cus_1\",\n  \"items\": [ { \"sku\": \"CAP\", \"qty\": \"1\" } ]\n}";
    registry
        .validate(&files, "orders.v1.OrderService", "CreateOrder", quoted)
        .unwrap();

    // What the proto itself rules out is still caught, with its line.
    let unknown = registry
        .validate(&files, "orders.v1.OrderService", "CreateOrder", "{\n  \"nope\": 1\n}")
        .unwrap_err();
    assert_eq!(unknown.line, 2, "{unknown:?}");
    assert!(unknown.message.contains("nope"), "{unknown:?}");
    let wrong_type = registry
        .validate(
            &files,
            "orders.v1.OrderService",
            "CreateOrder",
            "{\n  \"customer_id\": 5\n}",
        )
        .unwrap_err();
    assert_eq!(wrong_type.line, 2, "{wrong_type:?}");
    // Named like the mock, with a fix when quoting is all it takes.
    assert_eq!(wrong_type.message, "customer_id must be text (string), not a number.");
    assert_eq!(wrong_type.fix.as_deref(), Some("{\n  \"customer_id\": \"5\"\n}"));
    let fixed = wrong_type.fix.unwrap();
    registry
        .validate(&files, "orders.v1.OrderService", "CreateOrder", &fixed)
        .unwrap();
    let nested = registry
        .validate(
            &files,
            "orders.v1.OrderService",
            "CreateOrder",
            "{\n  \"customer_id\": \"c\",\n  \"items\": [\n    { \"sku\": \"CAP\", \"qty\": \"one\" }\n  ]\n}",
        )
        .unwrap_err();
    assert_eq!(nested.message, "items[0].qty must be a number (int32), not text.");
    assert_eq!(nested.line, 4);
    assert_eq!(nested.fix, None);
}

#[test]
fn reports_parse_errors() {
    let dir = std::env::temp_dir().join(format!("funnel-proto-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("payments.proto");
    std::fs::write(
        &path,
        "syntax = \"proto3\";\nmessage Charge {\n  string id = 1\n  int64 amount = 2;\n}\n",
    )
    .unwrap();
    let err = ProtoxRegistry::new().load(&[path]).unwrap_err();
    assert!(err.contains("payments.proto"), "{err}");
}

#[test]
fn descriptor_set_works_without_the_proto_files() {
    let dir = std::env::temp_dir().join(format!("funnel-proto-set-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("common")).unwrap();
    std::fs::write(
        dir.join("common/money.proto"),
        "syntax = \"proto3\";\npackage common;\nmessage Money { int64 units = 1; }\n",
    )
    .unwrap();
    let main = dir.join("billing.proto");
    std::fs::write(
        &main,
        "syntax = \"proto3\";\npackage billing;\nimport \"common/money.proto\";\nimport \"google/protobuf/struct.proto\";\n\
         service Billing { rpc Pay(PayRequest) returns (google.protobuf.Struct); }\n\
         message PayRequest { common.Money amount = 1; }\n",
    )
    .unwrap();

    let bytes = ProtoxRegistry::new().descriptor_set(&[main]).unwrap();
    std::fs::remove_dir_all(&dir).unwrap(); // the .proto tree is gone

    let set = std::env::temp_dir().join(format!("funnel-set-{}.binpb", std::process::id()));
    std::fs::write(&set, bytes).unwrap();
    let registry = ProtoxRegistry::new();
    let schema = registry.load(std::slice::from_ref(&set)).unwrap();
    assert_eq!(schema.services[0].full_name, "billing.Billing");
    let example = registry
        .example_message(std::slice::from_ref(&set), "billing.Billing", "Pay")
        .unwrap();
    assert!(example.contains("\"units\""), "{example}");
    registry
        .validate(
            std::slice::from_ref(&set),
            "billing.Billing",
            "Pay",
            "{\"amount\": {\"units\": \"5\"}}",
        )
        .unwrap();
    let _ = std::fs::remove_file(set);
}

/// Imports like a real repo: relative to a root above the file, option-only
/// protos that aren't around, and a folder the user picked.
#[test]
fn imports_are_found_like_protoc_include_paths() {
    let base = std::env::temp_dir().join(format!("funnel-proto-imports-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let write = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p
    };
    write(
        "repo/proto/common/v1/money.proto",
        "syntax = \"proto3\";\npackage common.v1;\nimport \"common/v1/currency.proto\";\n\
         message Money { int64 units = 1; Currency currency = 2; }\n",
    );
    write(
        "repo/proto/common/v1/currency.proto",
        "syntax = \"proto3\";\npackage common.v1;\nenum Currency { EUR = 0; IDR = 1; }\n",
    );
    let orders = write(
        "repo/proto/orders/v1/orders.proto",
        r#"syntax = "proto3";
package orders.v1;
import "common/v1/money.proto";
import "google/api/annotations.proto";
import "validate/validate.proto";
import "google/protobuf/timestamp.proto";
// option (google.api.http) in a comment stays a comment
service Orders {
  rpc Create (CreateRequest) returns (common.v1.Money) {
    option (google.api.http) = { post: "/v1/orders" body: "*" };
  }
  rpc Get (CreateRequest) returns (common.v1.Money) {}
}
message CreateRequest {
  string id = 1 [(validate.rules).string = {min_len: 1, max_len: 64}];
  common.v1.Money total = 2 [deprecated = true, (validate.rules).message.required = true];
  google.protobuf.Timestamp at = 3;
  string note = 4 [json_name = "memo"];
}
"#,
    );
    let registry = ProtoxRegistry::new();
    let files = vec![orders.clone()];
    let schema = registry.load(&files).unwrap();
    assert_eq!(schema.services[0].full_name, "orders.v1.Orders");
    registry
        .validate(
            &files,
            "orders.v1.Orders",
            "Create",
            r#"{"id": "o1", "total": {"units": "5", "currency": "IDR"}, "memo": "x"}"#,
        )
        .unwrap();
    // To copy them as they are: the file and every import on disk (not the
    // option-only ones that aren't there, nor Google's built-in types).
    let sources = registry.source_files(&files).unwrap();
    let names: Vec<String> = sources
        .iter()
        .map(|(p, _)| p.strip_prefix(&base).unwrap().to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        names,
        [
            "repo/proto/common/v1/currency.proto",
            "repo/proto/common/v1/money.proto",
            "repo/proto/orders/v1/orders.proto"
        ]
    );
    assert!(String::from_utf8_lossy(&sources[1].1).contains("message Money"));
    // Bundled for the workspace, it still works without the tree.
    let set = registry.descriptor_set(&files).unwrap();
    let bundled = base.join("orders.binpb");
    std::fs::write(&bundled, set).unwrap();
    assert!(ProtoxRegistry::new().load(&[bundled]).is_ok());

    // An import that's nowhere: says which and what to choose.
    let lost = write(
        "elsewhere/svc.proto",
        "syntax = \"proto3\";\nimport \"shared/types.proto\";\nservice S { rpc A (shared.T) returns (shared.T); }\n",
    );
    let err = registry.load(std::slice::from_ref(&lost)).unwrap_err();
    assert_eq!(
        err,
        "Can't find shared/types.proto: it isn't next to the file or in a folder above it."
    );
    // …until the user points at the folder that has it.
    write(
        "libs/shared/types.proto",
        "syntax = \"proto3\";\npackage shared;\nmessage T { string v = 1; }\n",
    );
    registry.set_search_folders(vec![base.join("libs")]);
    assert_eq!(registry.load(&[lost]).unwrap().services[0].name, "S");
    let _ = std::fs::remove_dir_all(base);
}

/// The cache notices an edit to an imported file, not only to the chosen one.
#[test]
fn an_edited_import_is_read_again() {
    let base = std::env::temp_dir().join(format!("funnel-proto-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let shared = base.join("shared.proto");
    let write_shared = |fields: &str, age: u64| {
        std::fs::write(
            &shared,
            format!("syntax = \"proto3\";\npackage s;\nmessage M {{ {fields} }}\n"),
        )
        .unwrap();
        // A clear modification time: some file systems keep whole seconds.
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
        std::fs::File::options()
            .write(true)
            .open(&shared)
            .unwrap()
            .set_modified(at)
            .unwrap();
    };
    write_shared("string old = 1;", 60);
    let main = base.join("main.proto");
    std::fs::write(
        &main,
        "syntax = \"proto3\";\npackage m;\nimport \"shared.proto\";\nservice S { rpc A (s.M) returns (s.M); }\n",
    )
    .unwrap();
    let registry = ProtoxRegistry::new();
    let example = |r: &ProtoxRegistry| r.example_message(std::slice::from_ref(&main), "m.S", "A").unwrap();
    assert!(!example(&registry).contains("added"));
    write_shared("string old = 1; string added = 2;", 0);
    assert!(example(&registry).contains("added"));
    let _ = std::fs::remove_dir_all(base);
}
