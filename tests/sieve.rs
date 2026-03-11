use serde_json::json;
use tokensieve::sieve::prune;

#[test]
fn prunes_nulls_and_empties() {
    let input = json!({"a": 1, "b": null, "c": "", "d": [], "e": {}});
    assert_eq!(prune(input), json!({"a": 1}));
}

#[test]
fn prunes_nested() {
    let input = json!({"outer": {"inner": null, "keep": 42}});
    assert_eq!(prune(input), json!({"outer": {"keep": 42}}));
}

#[test]
fn prunes_array_elements() {
    let input = json!([1, null, "", 2]);
    assert_eq!(prune(input), json!([1, 2]));
}

#[test]
fn replaces_base64_blob_200_chars() {
    let blob = "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSUR".repeat(6); // ~264 chars
    let input = json!({"certificateData": blob.clone()});
    let result = prune(input);
    let val = result["certificateData"].as_str().unwrap();
    assert!(val.starts_with("<base64 "), "expected placeholder, got: {val}");
    assert!(val.ends_with(" chars>"));
}

#[test]
fn replaces_base64_blob_nested_data_key() {
    let blob = "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSUR".repeat(6); // ~264 chars
    let input = json!({"certificateAuthority": {"data": blob.clone()}});
    let result = prune(input);
    let val = result["certificateAuthority"]["data"].as_str().unwrap();
    assert!(val.starts_with("<base64 "), "expected placeholder for nested blob, got: {val}");
    assert!(val.ends_with(" chars>"));
}

#[test]
fn replaces_very_long_base64_without_key_hint() {
    let blob = "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSUR".repeat(12); // ~528 chars
    let input = json!({"someField": blob});
    let result = prune(input);
    let val = result["someField"].as_str().unwrap();
    assert!(val.starts_with("<base64 "), "expected placeholder for very long blob, got: {val}");
}

#[test]
fn medium_base64_without_key_hint_is_scrubbed() {
    let blob = "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSUR".repeat(5); // ~220 chars
    let input = json!({"token": blob.clone()});
    let result = prune(input);
    let val = result["token"].as_str().unwrap();
    assert!(val.starts_with("<base64 "), "expected redaction of medium blob, got: {val}");
}

#[test]
fn keeps_short_base64_like_strings() {
    let input = json!({"id": "abc123XYZ=", "name": "keep-me"});
    let result = prune(input);
    assert_eq!(result["id"], "abc123XYZ=");
}

#[test]
fn keeps_human_readable_long_strings() {
    let readable = "This is a long human readable description that exceeds 64 characters easily and contains spaces and punctuation! It should never be redacted by the sieve under any circumstances.";
    let input = json!({"description": readable});
    let result = prune(input);
    assert_eq!(result["description"], readable);
}
