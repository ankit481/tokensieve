use serde_json::json;
use std::collections::HashMap;
use tokensieve::pvfn::{build_abbrev_map, camel_initials, format};

#[test]
fn flat_object_emits_path_value_lines() {
    let v = json!({"InstanceId": "i-abc", "InstanceType": "m5.xlarge"});
    let out = format(&v);
    assert!(out.contains("InstanceId=i-abc"), "got: {out}");
    assert!(out.contains("InstanceType=m5.xlarge"), "got: {out}");
}

#[test]
fn nested_object_uses_dot_notation() {
    let v = json!({"State": {"Name": "running", "Code": 16}});
    let out = format(&v);
    assert!(out.contains("State.Code=16"), "got: {out}");
    assert!(out.contains("State.Name=running"), "got: {out}");
}

#[test]
fn array_uses_numeric_indices() {
    let v = json!({"items": [{"id": "a"}, {"id": "b"}]});
    let out = format(&v);
    assert!(out.contains("items:"), "expected hybrid block anchor: {out}");
    assert!(out.contains("schema:[id]"), "expected schema header: {out}");
    assert!(out.contains("- [a]"), "expected data row a: {out}");
    assert!(out.contains("- [b]"), "expected data row b: {out}");
}

#[test]
fn abbreviation_map_emitted_for_repeated_long_keys() {
    let v = json!([
        {"NetworkInterfaces": [{"SubnetId": "s1"}], "InstanceId": "i-1"},
        {"NetworkInterfaces": [{"SubnetId": "s2"}], "InstanceId": "i-2"},
        {"NetworkInterfaces": [{"SubnetId": "s3"}], "InstanceId": "i-3"}
    ]);
    let out = format(&v);
    assert!(out.contains("@map"), "expected @map header: {out}");
    assert!(out.contains("NI=NetworkInterfaces"), "expected NI abbrev: {out}");
}

#[test]
fn nulls_and_empties_omitted() {
    let v = json!({"a": null, "b": "", "c": [], "d": {}, "e": "keep"});
    let out = format(&v);
    assert!(!out.contains("a="), "null should be omitted");
    assert!(!out.contains("b="), "empty string should be omitted");
    assert!(!out.contains("c="), "empty array should be omitted");
    assert!(!out.contains("d="), "empty object should be omitted");
    assert!(out.contains("e=keep"), "non-empty value must be present");
}

#[test]
fn dense_nested_array_becomes_hybrid_block() {
    let v = json!({
        "cluster": "prod",
        "NodePools": [
            {"name": "default", "instance_type": "m5.xlarge", "desired": 3},
            {"name": "gpu",     "instance_type": "g4dn.2xl",  "desired": 2}
        ]
    });
    let out = format(&v);
    assert!(out.contains("NodePools:\n"), "expected hybrid anchor: {out}");
    assert!(out.contains("schema:["), "expected schema line: {out}");
    assert!(out.contains("default"), "expected data value: {out}");
    assert!(out.contains("gpu"), "expected data value: {out}");
}

#[test]
fn sparse_array_uses_indexed_paths_not_hybrid() {
    let v = json!([
        {"only_in_first": "x"},
        {"only_in_second": "y"}
    ]);
    let out = format(&v);
    assert!(!out.contains("schema:["), "sparse array should NOT use hybrid: {out}");
    assert!(out.contains("only_in_first=x"), "got: {out}");
    assert!(out.contains("only_in_second=y"), "got: {out}");
}

#[test]
fn camel_initials_correct() {
    assert_eq!(camel_initials("NetworkInterfaces"), "NI");
    assert_eq!(camel_initials("PrivateIpAddresses"), "PIA");
    assert_eq!(camel_initials("SecurityGroups"), "SG");
    assert_eq!(camel_initials("BlockDeviceMappings"), "BDM");
    assert_eq!(camel_initials("VpcId"), "VI");
    assert_eq!(camel_initials("subnet"), "S");
}

#[test]
fn abbreviation_collision_resolved_with_digit() {
    let counts: HashMap<String, usize> = [
        ("SecurityGroups".to_string(), 3usize),
        ("StateGroups".to_string(), 3usize),
    ]
    .into_iter()
    .collect();
    let map = build_abbrev_map(&counts);
    let abbrevs: Vec<&str> = map.values().map(String::as_str).collect();
    assert!(abbrevs.contains(&"SG"), "first collision should get base abbrev");
    assert!(
        abbrevs.iter().any(|a| a.starts_with("SG") && a.len() > 2),
        "second collision should get digit suffix, got: {:?}",
        abbrevs
    );
}
