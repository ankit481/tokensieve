//! # Deduper — Structural Redundancy Eliminator
//!
//! Implements two generalizable, domain-agnostic compression passes that target
//! the two most common forms of token waste in cloud API responses:
//!
//! ## Pass 1 — Epoch Timestamp Stripping
//!
//! Any integer value greater than `10^12` is almost certainly a Unix millisecond
//! timestamp (year 2001 in epoch-ms). These are unreadable to an LLM and waste
//! tokens. They are stripped unconditionally before deduplication.
//!
//! ```text
//! "last_restarted_time": 1772633534144   → stripped
//! "start_timestamp":     1748860280671   → stripped
//! "num_workers":         0               → kept (below threshold)
//! ```
//!
//! ## Pass 2 — First-Seen-Wins Deduplication
//!
//! Cloud APIs routinely embed the same scalar value in multiple places — a resource ID
//! at the top level and again inside a `tags`, `metadata`, or `default_tags` block.
//! This pass traverses the JSON tree depth-first and drops any field whose scalar
//! value has already appeared elsewhere in the same document.
//!
//! ```text
//! { "cluster_id": "abc123",                 ← kept   (first occurrence)
//!   "default_tags": {
//!     "ClusterId": "abc123",                ← stripped (duplicate)
//!     "ClusterName": "my-cluster"           ← stripped (duplicate of cluster_name)
//!   }}
//! ```
//!
//! ### Scoping rule for arrays
//!
//! When the root value is an array, deduplication is scoped **per element** — each
//! object in a list of resources gets its own independent seen-set. This prevents
//! cross-element interference: two clusters that share a region string should each
//! display their region, not have the second one stripped.
//!
//! ### Key ordering
//!
//! Object keys are visited in **alphabetical order** to make traversal deterministic.
//! Earlier keys (alphabetically) have priority — their values are "seen first" and
//! later duplicate occurrences are stripped. In practice this means top-level
//! descriptive fields (`cluster_id`, `cluster_name`) win over nested tag blocks
//! (`default_tags`, `metadata`) which tend to start with later letters.

use serde_json::{Map, Value};
use std::collections::HashSet;

/// Millisecond epoch timestamps start around year 2001.
/// Any integer above this threshold is treated as an unreadable timestamp and stripped.
const EPOCH_MS_THRESHOLD: i64 = 1_000_000_000_000;

/// Runs both passes in sequence: epoch stripping first, then deduplication.
///
/// Order matters: stripping epochs before deduplication ensures two identical
/// timestamps don't accidentally preserve one of them via the seen-set.
pub fn compress(value: Value) -> Value {
    let no_epochs = strip_epochs(value);
    deduplicate(no_epochs)
}

/// Removes integer fields whose value exceeds `EPOCH_MS_THRESHOLD`.
///
/// Recurses into objects and arrays without touching non-integer values.
fn strip_epochs(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let result: Map<String, Value> = map
                .into_iter()
                .filter_map(|(k, v)| match &v {
                    Value::Number(n) if n.as_i64().map(|i| i > EPOCH_MS_THRESHOLD).unwrap_or(false) => {
                        None // drop epoch timestamp
                    }
                    _ => Some((k, strip_epochs(v))),
                })
                .collect();
            Value::Object(result)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(strip_epochs).collect()),
        other => other,
    }
}

/// Applies first-seen-wins deduplication across the value tree.
///
/// ## Scoping rules
///
/// - **Root array**: each element gets a completely fresh seen-set (no cross-element
///   suppression). This handles lists of independent resources (clusters, instances).
///
/// - **Nested array** (e.g. `NetworkInterfaces`, `SecurityGroups` inside an object):
///   each element gets a **snapshot copy** of the parent's seen-set at the point the
///   array begins. Two effects:
///   1. Siblings cannot suppress each other's values — `NI[0].SubnetId` and
///      `NI[1].SubnetId` are both kept even when equal.
///   2. Values already seen at parent scope are still filtered from every element —
///      a `VpcId` that echoes the outer `vpc_id` field is still stripped.
///
/// - **Root object / all other shapes**: one shared seen-set across the whole document.
fn deduplicate(value: Value) -> Value {
    match value {
        Value::Array(arr) => {
            // Per-element scope: each object in the list gets a clean seen-set.
            let items: Vec<Value> = arr
                .into_iter()
                .map(|item| {
                    let mut seen = HashSet::new();
                    strip_seen(item, &mut seen).unwrap_or(Value::Null)
                })
                .filter(|v| !matches!(v, Value::Null))
                .collect();
            Value::Array(items)
        }
        _ => {
            let mut seen = HashSet::new();
            strip_seen(value, &mut seen).unwrap_or(Value::Null)
        }
    }
}

/// Recursively traverses `value`, dropping scalar fields whose serialized value
/// is already present in `seen`. Adds newly encountered scalars to `seen`.
///
/// ## Object traversal — two-pass strategy
///
/// Arrays within an object are processed **after** all non-array fields. This
/// ensures the seen-set snapshot given to each array element includes every
/// direct scalar of the parent object, regardless of alphabetical key order.
///
/// Within each pass, keys are sorted alphabetically for deterministic output.
fn strip_seen(value: Value, seen: &mut HashSet<String>) -> Option<Value> {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            // Alphabetical order gives deterministic priority to earlier keys.
            entries.sort_by(|a, b| a.0.cmp(&b.0));

            // Split into non-arrays (scalars + nested objects) and arrays.
            // Non-arrays are processed first so arrays snapshot a seen-set that
            // already includes all parent-level scalar values.
            let (non_arrays, arrays): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|(_, v)| !matches!(v, Value::Array(_)));

            let mut result = Map::new();

            // Pass 1 — scalars and nested objects: build the seen-set.
            for (k, v) in non_arrays {
                match &v {
                    Value::String(_) | Value::Number(_) | Value::Bool(_) => {
                        let repr = v.to_string();
                        if seen.insert(repr) {
                            result.insert(k, v);
                        }
                    }
                    Value::Null => {}
                    _ => {
                        if let Some(pruned) = strip_seen(v, seen) {
                            result.insert(k, pruned);
                        }
                    }
                }
            }

            // Pass 2 — arrays: each element gets a snapshot of the now-complete
            // parent seen-set (including all scalars from pass 1).
            for (k, v) in arrays {
                if let Some(pruned) = strip_seen(v, seen) {
                    result.insert(k, pruned);
                }
            }

            if result.is_empty() {
                None
            } else {
                Some(Value::Object(result))
            }
        }
        Value::Array(arr) => {
            // Nested arrays: each element gets a snapshot of the seen-set at the
            // point the array starts. This means:
            //   - Sibling elements cannot suppress each other's values.
            //   - Values already seen in the enclosing object are still filtered.
            // The parent's `seen` is NOT mutated — the array is a scope boundary.
            let snapshot = seen.clone();
            let items: Vec<Value> = arr
                .into_iter()
                .filter_map(|item| {
                    let mut element_seen = snapshot.clone();
                    strip_seen(item, &mut element_seen)
                })
                .collect();
            if items.is_empty() {
                None
            } else {
                Some(Value::Array(items))
            }
        }
        // Scalar at root — shouldn't happen after sieve, but pass through safely.
        other => Some(other),
    }
}

