use serde_json::json;
use tokensieve::deduper::compress;

#[test]
fn strips_epoch_timestamps() {
    let input = json!({"name": "cluster", "start_time": 1748860280671i64, "workers": 4});
    let result = compress(input);
    assert!(result.get("start_time").is_none(), "epoch should be stripped");
    assert!(result.get("name").is_some());
    assert!(result.get("workers").is_some());
}

#[test]
fn keeps_small_integers() {
    let input = json!({"workers": 4, "port": 8080});
    let result = compress(input);
    assert_eq!(result["workers"], 4);
    assert_eq!(result["port"], 8080);
}

#[test]
fn deduplicates_repeated_scalar() {
    let input = json!({
        "cluster_id": "abc123",
        "cluster_name": "my-cluster",
        "default_tags": {
            "ClusterId": "abc123",
            "ClusterName": "my-cluster"
        }
    });
    let result = compress(input);
    assert!(result.get("cluster_id").is_some(), "first occurrence kept");
    let tags = result.get("default_tags");
    assert!(tags.is_none() || tags.unwrap().as_object().map(|o| o.is_empty()).unwrap_or(false));
}

#[test]
fn per_element_scope_for_root_array() {
    let input = json!([
        {"cluster_id": "a1", "region": "us-east-1"},
        {"cluster_id": "a2", "region": "us-east-1"}
    ]);
    let result = compress(input);
    let arr = result.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert!(arr[0].get("region").is_some());
    assert!(arr[1].get("region").is_some());
}

#[test]
fn first_seen_wins_alphabetical() {
    let input = json!({
        "cluster_id": "abc123",
        "default_tags": {"ClusterId": "abc123"}
    });
    let result = compress(input);
    assert_eq!(result["cluster_id"], "abc123");
    assert!(result.get("default_tags").is_none()
        || result["default_tags"].as_object().unwrap().is_empty());
}

#[test]
fn nested_array_siblings_keep_equal_values() {
    let input = json!({
        "instance_id": "i-abc123",
        "NetworkInterfaces": [
            {"SubnetId": "subnet-xyz", "MacAddress": "0e:11:22:33:44:55"},
            {"SubnetId": "subnet-xyz", "MacAddress": "0e:aa:bb:cc:dd:ee"}
        ]
    });
    let result = compress(input);
    let ifaces = result["NetworkInterfaces"].as_array().unwrap();
    assert_eq!(ifaces.len(), 2, "both interfaces should survive");
    assert!(ifaces[0].get("SubnetId").is_some(), "NI[0] SubnetId kept");
    assert!(ifaces[1].get("SubnetId").is_some(), "NI[1] SubnetId kept despite equal value");
}

#[test]
fn parent_seen_still_filters_nested_array_elements() {
    let input = json!({
        "vpc_id": "vpc-123",
        "NetworkInterfaces": [
            {"VpcId": "vpc-123", "SubnetId": "subnet-abc"},
            {"VpcId": "vpc-123", "SubnetId": "subnet-def"}
        ]
    });
    let result = compress(input);
    let ifaces = result["NetworkInterfaces"].as_array().unwrap();
    assert!(ifaces[0].get("VpcId").is_none(), "NI[0] VpcId stripped (parent-seen)");
    assert!(ifaces[1].get("VpcId").is_none(), "NI[1] VpcId stripped (parent-seen)");
    assert!(ifaces[0].get("SubnetId").is_some());
    assert!(ifaces[1].get("SubnetId").is_some());
}

#[test]
fn deeply_nested_arrays_also_scoped() {
    let input = json!({
        "instance_id": "i-abc",
        "NetworkInterfaces": [{
            "PrivateIpAddresses": [
                {"PrivateIpAddress": "10.0.0.1", "Primary": true},
                {"PrivateIpAddress": "10.0.0.2", "Primary": false}
            ]
        }]
    });
    let result = compress(input);
    let ips = &result["NetworkInterfaces"][0]["PrivateIpAddresses"];
    let arr = ips.as_array().unwrap();
    assert_eq!(arr.len(), 2, "both IP entries should survive");
    assert_eq!(arr[0]["PrivateIpAddress"], "10.0.0.1");
    assert_eq!(arr[1]["PrivateIpAddress"], "10.0.0.2");
}
