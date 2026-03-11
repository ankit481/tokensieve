use serde_json::json;
use tokensieve::router::route;

#[test]
fn list_of_objects_becomes_schema_yaml() {
    let v = json!([{"name": "alice", "age": 30}, {"name": "bob", "age": 25}]);
    let (output, shape) = route(&v);
    assert_eq!(shape, "SchemaYAML");
    assert!(output.contains("schema:"));
    assert!(output.contains("data:"));
    assert!(output.contains("- age"));
    assert!(output.contains("- name"));
    assert!(output.contains("alice"));
}

#[test]
fn nested_keys_flattened_to_dot_notation() {
    let v = json!([
        {"cluster_id": "abc", "aws_attributes": {"availability": "ON_DEMAND", "zone_id": "auto"}},
        {"cluster_id": "def", "aws_attributes": {"availability": "SPOT", "zone_id": "us-east-1a"}}
    ]);
    let (output, shape) = route(&v);
    assert_eq!(shape, "SchemaYAML");
    assert!(output.contains("aws_attributes.availability"));
    assert!(output.contains("aws_attributes.zone_id"));
    assert!(output.contains("ON_DEMAND"));
    assert!(output.contains("SPOT"));
}

#[test]
fn scalar_array_joined_in_value() {
    let v = json!([{"name": "sp1", "privileges": ["SELECT", "USE_CATALOG"]}]);
    let (output, _) = route(&v);
    assert!(output.contains("SELECT, USE_CATALOG"));
}

#[test]
fn missing_keys_filled_with_dash() {
    let v = json!([{"a": 1}, {"a": 2, "b": 3}]);
    let (output, _) = route(&v);
    assert!(output.contains("- ["));
    assert!(output.contains('-'));
}

#[test]
fn non_list_becomes_pvfn() {
    let v = json!({"a": {"b": {"c": 1}}});
    let (output, shape) = route(&v);
    assert_eq!(shape, "PVFN");
    assert!(output.contains("a.b.c=1"), "got: {output}");
}

#[test]
fn mixed_array_becomes_pvfn() {
    let v = json!([1, "two", {"three": 3}]);
    let (output, shape) = route(&v);
    assert_eq!(shape, "PVFN");
    assert!(!output.is_empty());
}

#[test]
fn special_chars_quoted_in_flow_sequence() {
    let v = json!([{"cmd": "local[*, 4]", "arn": "arn:aws:iam::123:role/foo"}]);
    let (output, _) = route(&v);
    assert!(output.contains("\"local[*, 4]\""));
    assert!(output.contains("\"arn:aws:iam::123:role/foo\""));
}

#[test]
fn auto_unwrap_single_key_wrapper() {
    let v = json!({"Reservations": [
        {"id": "i-abc", "type": "t3.large"},
        {"id": "i-def", "type": "m5.xlarge"}
    ]});
    let (output, shape) = route(&v);
    assert_eq!(shape, "SchemaYAML");
    assert!(output.contains("schema:"));
    assert!(output.contains("- id"));
    assert!(output.contains("i-abc"));
}

#[test]
fn no_unwrap_multi_key_object() {
    let v = json!({"items": [{"a": 1}], "count": 1});
    let (output, shape) = route(&v);
    assert_eq!(shape, "PVFN");
    assert!(output.contains("count=1"), "got: {output}");
}

#[test]
fn flatten_through_single_element_nested_array() {
    let v = json!([{
        "id": "i-abc",
        "NetworkInterfaces": [{"PublicIp": "1.2.3.4", "SubnetId": "sub-123"}]
    }]);
    let (output, shape) = route(&v);
    assert_eq!(shape, "SchemaYAML");
    assert!(output.contains("NetworkInterfaces.PublicIp"));
    assert!(output.contains("NetworkInterfaces.SubnetId"));
    assert!(output.contains("1.2.3.4"));
}

#[test]
fn flatten_through_multi_element_nested_array() {
    let v = json!([{
        "id": "i-abc",
        "SecurityGroups": [
            {"GroupName": "sg1"},
            {"GroupName": "sg2"}
        ]
    }]);
    let (output, shape) = route(&v);
    assert_eq!(shape, "SchemaYAML");
    assert!(output.contains("SecurityGroups[0].GroupName"));
    assert!(output.contains("SecurityGroups[1].GroupName"));
    assert!(output.contains("sg1"));
    assert!(output.contains("sg2"));
}
