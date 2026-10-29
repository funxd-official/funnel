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
