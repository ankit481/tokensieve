use tokensieve::auditor::{audit, count_tokens};

#[test]
fn audit_shows_savings() {
    let original = r#"{"key": "value", "null_field": null, "empty": ""}"#;
    let compressed = "key: value\n";
    let receipt = audit(original, compressed, "YAML");
    assert!(receipt.contains("[TokenSieve]"));
    assert!(receipt.contains("YAML"));
}

#[test]
fn count_tokens_nonzero() {
    assert!(count_tokens("hello world") > 0);
}

#[test]
fn receipt_contains_all_fields() {
    let original = r#"{"InstanceId":"i-abc","InstanceType":"m5.xlarge","State":{"Name":"running"}}"#;
    let compressed = "InstanceId=i-abc\nInstanceType=m5.xlarge\nState.Name=running\n";
    let receipt = audit(original, compressed, "PVFN");
    assert!(receipt.starts_with("[TokenSieve]"));
    assert!(receipt.contains("Original:"));
    assert!(receipt.contains("Compressed:"));
    assert!(receipt.contains("Saved:"));
    assert!(receipt.contains("PVFN"));
    assert!(receipt.contains("tok"));
}

#[test]
fn savings_percentage_correct() {
    let long_json = r#"{"key":"value","null_field":null,"empty_array":[],"empty_obj":{}}"#;
    let short = "key=value\n";
    let receipt = audit(long_json, short, "PVFN");
    assert!(receipt.contains('%'), "receipt must contain percentage");
    assert!(!receipt.contains("(-"), "savings must not be negative");
}

#[test]
fn zero_original_tokens_does_not_panic() {
    let receipt = audit("", "some output", "PVFN");
    assert!(receipt.contains("0.0%"), "zero-token input must show 0.0% savings: {receipt}");
}

#[test]
fn compressed_larger_than_original_shows_zero_saved() {
    let tiny = r#"{"a":1}"#;
    let expanded = "a=1\n@map\nsome_long_abbreviation_map_header_that_makes_it_bigger\n";
    let receipt = audit(tiny, expanded, "PVFN");
    assert!(receipt.contains("Saved: 0"), "negative savings must clamp to 0: {receipt}");
}
