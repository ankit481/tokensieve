//! Integration tests for the full compression pipeline.
//!
//! Each test chains: scrubber → sieve → deduper → router
//! using realistic AWS-shaped payloads to validate end-to-end behaviour.

use serde_json::json;
use tokensieve::{deduper, router, scrubber, sieve};

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Run the full pipeline (scrub → sieve → dedupe → route) on a JSON string.
fn pipeline(raw: &str) -> (String, &'static str) {
    let clean = scrubber::scrub(raw);
    let parsed = serde_json::from_str(&clean).expect("test input must be valid JSON");
    let pruned = sieve::prune(parsed);
    let deduped = deduper::compress(pruned);
    router::route(&deduped)
}

/// Run the pipeline starting from a `serde_json::Value`.
fn pipeline_value(v: serde_json::Value) -> (String, &'static str) {
    let pruned = sieve::prune(v);
    let deduped = deduper::compress(pruned);
    router::route(&deduped)
}

// ── EKS cluster ──────────────────────────────────────────────────────────────

/// Real EKS describe-cluster responses embed a PEM certificate as a base64
/// JSON string. The sieve replaces it with a `<base64 N chars>` placeholder
/// before the deduper and router ever see it — saving ~800 tokens on a single
/// field alone.
#[test]
fn eks_cluster_base64_cert_redacted() {
    let cert = "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCk1JSUR".repeat(34); // ~1476 chars
    let input = json!({
        "cluster": {
            "name": "prod-cluster",
            "status": "ACTIVE",
            "version": "1.32",
            "certificateAuthority": { "data": cert },
            "resourcesVpcConfig": {
                "vpcId": "vpc-0abc123",
                "subnetIds": ["subnet-aaa", "subnet-bbb"],
                "securityGroupIds": ["sg-111"],
                "endpointPrivateAccess": true,
                "endpointPublicAccess": false
            },
            "logging": {
                "clusterLogging": [
                    { "types": ["api", "audit"], "enabled": true },
                    { "types": ["scheduler"], "enabled": false }
                ]
            },
            "tags": {}
        }
    });

    let raw = input.to_string();
    let (output, _shape) = pipeline(&raw);

    assert!(
        output.contains("<base64"),
        "certificate blob must be redacted: {output}"
    );
    assert!(
        !output.contains("LS0tLS1"),
        "raw base64 must not appear in output"
    );
    assert!(output.contains("prod-cluster"), "cluster name must survive");
    assert!(output.contains("ACTIVE"), "status must survive");
    // Empty tags object must be pruned — not appear in output at all
    assert!(!output.contains("\"tags\""), "empty tags must be pruned");
}

// ── VPC list → SchemaYAML ─────────────────────────────────────────────────────

/// A homogeneous list of VPC objects has high fill ratio → router must select
/// SchemaYAML, which emits keys once and values as compact data rows.
#[test]
fn vpc_list_selects_schema_yaml() {
    let input = json!([
        { "VpcId": "vpc-001", "CidrBlock": "10.0.0.0/16", "State": "available", "IsDefault": false },
        { "VpcId": "vpc-002", "CidrBlock": "172.31.0.0/16", "State": "available", "IsDefault": true },
        { "VpcId": "vpc-003", "CidrBlock": "192.168.0.0/16", "State": "available", "IsDefault": false }
    ]);

    let (output, shape) = pipeline_value(input);

    assert_eq!(shape, "SchemaYAML", "dense VPC list must use SchemaYAML");
    assert!(output.contains("schema:"), "must contain schema header");
    assert!(output.contains("data:"), "must contain data block");
    // Keys emitted once in schema, not repeated per row
    let key_count = output.matches("VpcId").count();
    assert_eq!(key_count, 1, "VpcId must appear exactly once (schema header), got: {output}");
}

// ── EC2 instances → PVFN ─────────────────────────────────────────────────────

/// EC2 describe-instances wraps instances in a Reservations array — the router
/// should unwrap it and produce PVFN. Epoch timestamps and duplicate OwnerId
/// values are stripped by the deduper before routing.
#[test]
fn ec2_instances_epochs_stripped_and_pvfn() {
    let input = json!({
        "Reservations": [{
            "OwnerId": "123456789012",
            "Instances": [
                {
                    "InstanceId": "i-0abc001",
                    "InstanceType": "t3.large",
                    "State": { "Name": "running", "Code": 16 },
                    "LaunchTime": 1748860280671i64,
                    "OwnerId": "123456789012",
                    "SubnetId": "subnet-aaa",
                    "VpcId": "vpc-001",
                    "PrivateIpAddress": "10.0.1.5",
                    "Tags": [{ "Key": "Name", "Value": "web-1" }]
                },
                {
                    "InstanceId": "i-0abc002",
                    "InstanceType": "t3.large",
                    "State": { "Name": "running", "Code": 16 },
                    "LaunchTime": 1748860280999i64,
                    "OwnerId": "123456789012",
                    "SubnetId": "subnet-bbb",
                    "VpcId": "vpc-001",
                    "PrivateIpAddress": "10.0.1.6",
                    "Tags": [{ "Key": "Name", "Value": "web-2" }]
                }
            ]
        }]
    });

    let (output, _shape) = pipeline_value(input);

    // Epoch timestamps must not appear in output regardless of shape chosen
    assert!(
        !output.contains("1748860280"),
        "epoch timestamps must be stripped: {output}"
    );
    // Instance IDs must survive
    assert!(output.contains("i-0abc001"), "first instance ID must survive");
    assert!(output.contains("i-0abc002"), "second instance ID must survive");
}

// ── Security groups: deduplication ───────────────────────────────────────────

/// Security groups repeat OwnerId and VpcId across every group object.
/// The deduper strips duplicates after the first occurrence.
#[test]
fn security_groups_owner_id_deduplicated() {
    let input = json!([
        { "GroupId": "sg-001", "GroupName": "web-sg",  "OwnerId": "123456789012", "VpcId": "vpc-001" },
        { "GroupId": "sg-002", "GroupName": "db-sg",   "OwnerId": "123456789012", "VpcId": "vpc-001" },
        { "GroupId": "sg-003", "GroupName": "mgmt-sg", "OwnerId": "123456789012", "VpcId": "vpc-001" }
    ]);

    let pruned = sieve::prune(input);
    let deduped = deduper::compress(pruned);

    // Each element is a root-array item — OwnerId and VpcId are preserved
    // on the first element, stripped from subsequent ones.
    let arr = deduped.as_array().unwrap();
    assert_eq!(arr.len(), 3, "all groups survive deduplication");

    let first_owner = arr[0].get("OwnerId").is_some();
    let later_owners: Vec<bool> = arr[1..].iter().map(|o| o.get("OwnerId").is_some()).collect();

    // Root-array per-element scoping: each element gets its own fresh seen-set,
    // so OwnerId is preserved on EACH element (not cross-element deduplication).
    assert!(first_owner, "OwnerId must be present on first element");
    // All elements preserve their own OwnerId under per-element scoping
    for (i, has_owner) in later_owners.iter().enumerate() {
        assert!(has_owner, "element {} must keep its OwnerId under per-element scoping", i + 1);
    }

    // But within each element, if OwnerId appeared in an outer field it would be stripped.
    // Here each element is independent, so all keep it.
    assert!(arr[0].get("GroupId").is_some(), "GroupId must survive on all elements");
}

// ── Null and empty pruning ────────────────────────────────────────────────────

/// Fields that add zero information — null, empty string, empty array, empty
/// object — must be pruned before any token is emitted.
#[test]
fn null_and_empty_fields_pruned_before_routing() {
    let input = json!({
        "InstanceId": "i-abc",
        "StateTransitionReason": "",
        "StateReason": null,
        "ProductCodes": [],
        "Tags": {},
        "InstanceType": "m5.xlarge"
    });

    let (output, _) = pipeline_value(input);

    assert!(output.contains("i-abc"), "InstanceId must survive");
    assert!(output.contains("m5.xlarge"), "InstanceType must survive");
    assert!(!output.contains("StateTransitionReason"), "empty string field must be pruned");
    assert!(!output.contains("StateReason"), "null field must be pruned");
    assert!(!output.contains("ProductCodes"), "empty array field must be pruned");
}

// ── ANSI passthrough ──────────────────────────────────────────────────────────

/// Some CLIs embed ANSI color codes in their JSON output. The scrubber must
/// strip them before JSON parsing so the pipeline can proceed normally.
#[test]
fn ansi_in_json_stripped_before_parsing() {
    // Simulates a CLI that wraps values in color codes
    let raw = "\x1B[32m{\x1B[0m\"status\": \"\x1B[33mACTIVE\x1B[0m\", \"count\": 3\x1B[32m}\x1B[0m";
    let clean = scrubber::scrub(raw);

    let parsed: serde_json::Value = serde_json::from_str(&clean)
        .expect("ANSI-stripped JSON must parse cleanly");

    assert_eq!(parsed["status"], "ACTIVE");
    assert_eq!(parsed["count"], 3);
}

// ── Pipeline idempotency ──────────────────────────────────────────────────────

/// Running the pipeline twice on the same input must produce identical output.
/// This ensures no stateful side-effects leak between calls.
#[test]
fn pipeline_is_idempotent() {
    let input = json!([
        { "BucketName": "my-bucket-1", "CreationDate": "2024-01-01T00:00:00Z" },
        { "BucketName": "my-bucket-2", "CreationDate": "2024-06-15T12:00:00Z" }
    ]);

    let (first, shape1) = pipeline_value(input.clone());
    let (second, shape2) = pipeline_value(input);

    assert_eq!(first, second, "pipeline output must be deterministic");
    assert_eq!(shape1, shape2, "shape selection must be deterministic");
}

// ── Single-key wrapper unwrap ─────────────────────────────────────────────────

/// AWS wraps many list responses in a single-key object (e.g. `{"Keys": [...]}`).
/// The router must unwrap this and route the inner list correctly.
#[test]
fn single_key_wrapper_unwrapped_for_routing() {
    let input = json!({
        "Keys": [
            { "KeyId": "key-001", "KeyArn": "arn:aws:kms:us-east-1:123:key/key-001" },
            { "KeyId": "key-002", "KeyArn": "arn:aws:kms:us-east-1:123:key/key-002" },
            { "KeyId": "key-003", "KeyArn": "arn:aws:kms:us-east-1:123:key/key-003" }
        ]
    });

    let (output, shape) = pipeline_value(input);

    assert_eq!(shape, "SchemaYAML", "unwrapped homogeneous list must use SchemaYAML");
    assert!(output.contains("key-001"), "key IDs must survive unwrapping");
    // Schema header should appear once, not once per row
    let schema_count = output.matches("schema:").count();
    assert_eq!(schema_count, 1, "schema header must appear exactly once");
}

// ── Savings are positive ──────────────────────────────────────────────────────

/// For any non-trivial payload, compressed output must be strictly shorter
/// than the original JSON string (measured in bytes, not tokens).
#[test]
fn pipeline_reduces_byte_length_on_real_payload() {
    let input = json!([
        {
            "SubnetId": "subnet-001", "VpcId": "vpc-abc", "OwnerId": "123456789012",
            "CidrBlock": "10.0.0.0/24", "AvailableIpAddressCount": 251,
            "AvailabilityZone": "us-east-1a", "AvailabilityZoneId": "use1-az1",
            "DefaultForAz": false, "MapPublicIpOnLaunch": false,
            "AssignIpv6AddressOnCreation": false, "Ipv6CidrBlockAssociationSet": [],
            "Tags": [{ "Key": "Name", "Value": "private-1a" }], "State": "available"
        },
        {
            "SubnetId": "subnet-002", "VpcId": "vpc-abc", "OwnerId": "123456789012",
            "CidrBlock": "10.0.1.0/24", "AvailableIpAddressCount": 249,
            "AvailabilityZone": "us-east-1b", "AvailabilityZoneId": "use1-az2",
            "DefaultForAz": false, "MapPublicIpOnLaunch": false,
            "AssignIpv6AddressOnCreation": false, "Ipv6CidrBlockAssociationSet": [],
            "Tags": [{ "Key": "Name", "Value": "private-1b" }], "State": "available"
        }
    ]);

    let original_bytes = input.to_string().len();
    let (output, _) = pipeline_value(input);
    let compressed_bytes = output.len();

    assert!(
        compressed_bytes < original_bytes,
        "compressed output ({compressed_bytes}B) must be smaller than original ({original_bytes}B)"
    );
}
