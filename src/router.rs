//! # Router — Shape-Aware Format Selector
//!
//! Selects the most token-efficient serialization for a JSON value.
//!
//! ## The Core Insight
//!
//! Both JSON and YAML repeat key names for every object in a list:
//!
//! ```yaml
//! # 50 clusters × "aws_attributes.availability" = 100 wasted tokens just for that key
//! - cluster_id: abc123
//!   aws_attributes:
//!     availability: ON_DEMAND   # key repeated 50×
//! - cluster_id: def456
//!   aws_attributes:
//!     availability: SPOT        # key repeated again
//! ```
//!
//! A Markdown table prints each key **once** as a header, regardless of list length.
//! The previous router bailed to YAML for nested objects (depth > 2). This version
//! **flattens nested objects to dot-notation key paths** and tabularizes everything:
//!
//! ```text
//! | cluster_id | aws_attributes.availability | aws_attributes.zone_id |
//! | ---        | ---                         | ---                    |
//! | abc123     | ON_DEMAND                   | auto                   |
//! | def456     | SPOT                        | us-east-1a             |
//! ```
//!
//! ## Routing Logic
//!
//! ```text
//! Is root a non-empty array where every element is an object?
//! │
//! ├── YES → Schema-YAML
//! │         Keys emitted once in a `schema:` block.
//! │         Values emitted as compact YAML flow sequences under `data:`.
//! │         ~11% leaner than Markdown table (no separator row, no pipes).
//! │
//! └── NO  → YAML
//!           For single objects, irregular trees, or mixed arrays.
//! ```
//!
//! ## Schema-YAML format
//!
//! ```yaml
//! schema:
//! - cluster_id
//! - aws_attributes.availability
//! - spark_version
//! data:
//! - [abc123, ON_DEMAND, 16.2.x-scala2.12]
//! - [def456, SPOT,      18.0.x-scala2.13]
//! ```
//!
//! An LLM reading this reconstructs `row[i].field = data[i][schema.index(field)]`.
//! The format is both token-efficient and semantically unambiguous.
//!
//! ## Array values within objects
//!
//! Arrays of scalars (e.g. `privileges: [SELECT, USE_CATALOG]`) are joined
//! as a comma-separated string: `SELECT, USE_CATALOG`.
//! Arrays of objects are serialized as compact JSON.

use crate::pvfn;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Minimum fraction of non-`-` cells required to use SchemaYAML.
///
/// Below this fill ratio the union schema has too many missing-field placeholders —
/// YAML is cheaper because it only emits keys that actually exist per object.
/// 0.55 means at least 55 % of cells must carry a real value.
const SCHEMA_YAML_MIN_FILL_RATIO: f64 = 0.55;

/// Selects the optimal format and serializes `value`.
///
/// Returns `(serialized_string, shape_label)` where `shape_label` is used
/// in the audit receipt (`"SchemaYAML"` or `"YAML"`).
pub fn route(value: &Value) -> (String, &'static str) {
    // Try direct list-of-objects first
    if is_list_of_objects(value) {
        if let Some(s) = to_schema_yaml(value) {
            return (s, "SchemaYAML");
        }
    }

    // Auto-unwrap: if root is an object with exactly one key whose value
    // is a non-empty array of objects, drill into it. This handles wrapper
    // patterns like {"Reservations": [...]}, {"clusters": [...]}, etc.
    if let Some(inner) = unwrap_single_key_array(value) {
        if is_list_of_objects(inner) {
            if let Some(s) = to_schema_yaml(inner) {
                return (s, "SchemaYAML");
            }
        }
    }

    // PVFN: path-value flattened notation for deeply nested / heterogeneous structures.
    // Replaces YAML as the fallback — no structural tokens, arbitrary depth, abbreviation map.
    let pvfn = pvfn::format(value);
    (pvfn, "PVFN")
}

/// If `v` is an object with exactly one key whose value is a non-empty array
/// of objects, returns a reference to that array. Otherwise returns `None`.
fn unwrap_single_key_array(v: &Value) -> Option<&Value> {
    let obj = v.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    let inner = obj.values().next()?;
    if is_list_of_objects(inner) {
        Some(inner)
    } else {
        None
    }
}

/// Returns `true` if `v` is a non-empty array where every element is an object.
///
/// No depth restriction — nested objects are handled by flattening, not by
/// bailing to YAML.
fn is_list_of_objects(v: &Value) -> bool {
    match v {
        Value::Array(arr) if !arr.is_empty() => {
            arr.iter().all(|item| matches!(item, Value::Object(_)))
        }
        _ => false,
    }
}

/// Recursively flattens a JSON object into dot-notation key → string-value pairs.
///
/// - Nested objects: `{"a": {"b": 1}}` → `"a.b" = "1"`
/// - Arrays of scalars: `{"tags": ["x","y"]}` → `"tags" = "x, y"`
/// - Arrays of objects: serialized as compact JSON in the cell
/// - Nulls: skipped (already pruned by sieve, but belt-and-suspenders)
fn flatten_object(obj: &serde_json::Map<String, Value>, prefix: &str, out: &mut BTreeMap<String, String>) {
    for (k, v) in obj {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };

        match v {
            Value::Object(nested) => flatten_object(nested, &key, out),

            Value::Array(arr) if arr.is_empty() => {} // skip empty arrays

            Value::Array(arr) => {
                let all_scalar = arr.iter().all(|x| !matches!(x, Value::Object(_) | Value::Array(_)));
                if all_scalar {
                    // Homogeneous scalar array → join for readability
                    let parts: Vec<String> = arr
                        .iter()
                        .filter(|x| !matches!(x, Value::Null))
                        .map(|x| match x {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect();
                    if !parts.is_empty() {
                        out.insert(key, parts.join(", "));
                    }
                } else {
                    // Array containing objects — flatten through them
                    let objects: Vec<&serde_json::Map<String, Value>> = arr
                        .iter()
                        .filter_map(|x| x.as_object())
                        .collect();

                    if objects.len() == 1 {
                        // Single-element array: flatten through without indexing
                        // e.g. NetworkInterfaces[0].PublicIp → NetworkInterfaces.PublicIp
                        flatten_object(objects[0], &key, out);
                    } else if objects.len() > 1 {
                        // Multi-element array: indexed keys
                        // e.g. SecurityGroups[0].GroupName, SecurityGroups[1].GroupName
                        for (i, obj) in objects.iter().enumerate() {
                            let indexed_key = format!("{key}[{i}]");
                            flatten_object(obj, &indexed_key, out);
                        }
                    } else {
                        // Mixed array with no objects — compact JSON fallback
                        let compact = serde_json::to_string(v).unwrap_or_default();
                        out.insert(key, compact);
                    }
                }
            }

            Value::Null => {} // skip

            Value::String(s) => {
                out.insert(key, s.clone());
            }

            other => {
                out.insert(key, other.to_string());
            }
        }
    }
}

/// Renders a list of objects as schema-separated YAML.
///
/// Emits field paths once in a `schema:` block, then emits each row as a
/// compact YAML flow sequence under `data:`. This eliminates key repetition
/// entirely while staying in a readable YAML format an LLM can reconstruct:
/// `row[i].field == data[i][schema.index(field)]`.
///
/// Missing keys are represented as `-` in the value sequence.
///
/// Returns `None` when the union schema is too sparse (fill ratio below
/// `SCHEMA_YAML_MIN_FILL_RATIO`), signalling the router to fall back to YAML.
fn to_schema_yaml(v: &Value) -> Option<String> {
    let arr = match v {
        Value::Array(a) => a,
        _ => return None,
    };

    let rows: Vec<BTreeMap<String, String>> = arr
        .iter()
        .filter_map(|item| item.as_object())
        .map(|obj| {
            let mut flat = BTreeMap::new();
            flatten_object(obj, "", &mut flat);
            flat
        })
        .collect();

    if rows.is_empty() {
        return None;
    }

    // Sorted union of all key paths — each appears exactly once in the schema block
    let headers: Vec<String> = rows
        .iter()
        .flat_map(|r| r.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    // Sparsity guard: if the schema union is too wide relative to actual data,
    // SchemaYAML generates more `-` filler tokens than it saves on key repetition.
    let total_cells = headers.len() * rows.len();
    let filled_cells: usize = rows.iter().map(|r| r.len()).sum();
    let fill_ratio = filled_cells as f64 / total_cells as f64;
    if fill_ratio < SCHEMA_YAML_MIN_FILL_RATIO {
        return None;
    }

    let mut out = String::new();

    // Schema block: one field path per line
    out.push_str("schema:\n");
    for h in &headers {
        out.push_str(&format!("- {h}\n"));
    }

    // Data block: one flow-sequence per row, values in schema order
    out.push_str("data:\n");
    for row in &rows {
        let values: Vec<String> = headers
            .iter()
            .map(|h| yaml_scalar(row.get(h).map(String::as_str).unwrap_or("-")))
            .collect();
        out.push_str(&format!("- [{}]\n", values.join(", ")));
    }

    Some(out)
}

/// Wraps a scalar value in double quotes if it contains characters that would
/// break a YAML flow sequence (`[val1, val2]`) — commas, colons, brackets, etc.
fn yaml_scalar(s: &str) -> String {
    let needs_quote = s.chars().any(|c| matches!(c, ',' | ':' | '[' | ']' | '{' | '}' | '"' | '\''));
    if needs_quote {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

