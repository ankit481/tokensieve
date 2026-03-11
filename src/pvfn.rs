//! # PVFN — Path-Value Flattened Notation
//!
//! Compresses nested JSON into one `path=value` line per leaf value, preceded
//! by a compact `@map` header that replaces repeated long key names with short
//! abbreviations derived from their camelCase/PascalCase initials.
//!
//! ## Format
//!
//! ```text
//! @map
//! NI=NetworkInterfaces
//! PIA=PrivateIpAddresses
//! SG=SecurityGroups
//!
//! Reservations.0.Instances.0.InstanceId=i-abc123
//! Reservations.0.Instances.0.InstanceType=m5.xlarge
//! Reservations.0.Instances.0.NI.0.SubnetId=subnet-xyz
//! Reservations.0.Instances.0.NI.0.PIA.0.PrivateIpAddress=10.0.1.5
//! Reservations.0.Instances.0.SG:
//!   schema:[GroupId, GroupName]
//!   data:
//!   - [sg-abc, my-sg]
//!   - [sg-def, other-sg]
//! ```
//!
//! ## Path encoding rules
//!
//! | JSON construct | PVFN encoding   |
//! |----------------|-----------------|
//! | Object field   | `.key`          |
//! | Array element  | `.N` (index)    |
//! | Null / empty   | Line omitted    |
//! | Base64 blob    | `<b64 N>`       |
//!
//! ## Hybrid inline Schema-YAML
//!
//! When a nested array is a dense, homogeneous list of objects (fill ratio ≥ 55%
//! and at least 2 elements), PVFN inlines a compact Schema-YAML block instead of
//! emitting one path-value line per cell. This avoids repeating the full path
//! prefix for every value in the array while keeping the parent structure in PVFN.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Minimum number of times a key must appear in the document to earn an abbreviation.
const ABBREV_MIN_COUNT: usize = 2;

/// Minimum key length to bother abbreviating. Short keys (≤ 6 chars) rarely save tokens.
const ABBREV_MIN_LEN: usize = 7;

/// Minimum fill ratio for an inline Schema-YAML hybrid block (mirrors the router guard).
const HYBRID_MIN_FILL: f64 = 0.55;

/// Format `value` as PVFN. Returns the full PVFN string.
pub fn format(value: &Value) -> String {
    let mut counts: HashMap<String, usize> = HashMap::new();
    count_keys(value, &mut counts);

    let abbrev = build_abbrev_map(&counts);

    let mut out = String::new();

    if !abbrev.is_empty() {
        out.push_str("@map\n");
        // Emit in abbreviation-alphabetical order for readability.
        let mut pairs: Vec<(&str, &str)> = abbrev
            .iter()
            .map(|(full, ab)| (ab.as_str(), full.as_str()))
            .collect();
        pairs.sort_by_key(|(ab, _)| *ab);
        for (ab, full) in &pairs {
            out.push_str(ab);
            out.push('=');
            out.push_str(full);
            out.push('\n');
        }
        out.push('\n');
    }

    emit_value(value, "", &abbrev, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Key counting
// ---------------------------------------------------------------------------

/// Recursively count occurrences of every object key in the JSON tree.
fn count_keys(v: &Value, counts: &mut HashMap<String, usize>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                *counts.entry(k.clone()).or_insert(0) += 1;
                count_keys(child, counts);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                count_keys(item, counts);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Abbreviation map
// ---------------------------------------------------------------------------

/// Build a `full_key → abbreviation` map for frequently-occurring long keys.
pub fn build_abbrev_map(counts: &HashMap<String, usize>) -> BTreeMap<String, String> {
    let mut candidates: Vec<&str> = counts
        .iter()
        .filter(|(k, &n)| n >= ABBREV_MIN_COUNT && k.len() >= ABBREV_MIN_LEN)
        .map(|(k, _)| k.as_str())
        .collect();
    candidates.sort(); // deterministic ordering

    let mut map: BTreeMap<String, String> = BTreeMap::new();
    // Track how many times each base abbreviation has been assigned (for collision resolution).
    let mut used: HashMap<String, usize> = HashMap::new();

    for key in candidates {
        let base = camel_initials(key);
        // Resolve collisions: if `base` is taken, try `base2`, `base3`, …
        let abbrev = {
            let counter = used.entry(base.clone()).or_insert(0);
            loop {
                let candidate = if *counter == 0 {
                    base.clone()
                } else {
                    format!("{}{}", base, counter)
                };
                *counter += 1;
                // Don't steal a name that is itself a key in the document.
                if !counts.contains_key(&candidate) {
                    break candidate;
                }
            }
        };
        map.insert(key.to_string(), abbrev);
    }

    map
}

/// Extract uppercase initials from a camelCase / PascalCase identifier.
///
/// `NetworkInterfaces` → `NI`, `PrivateIpAddresses` → `PIA`, `SecurityGroups` → `SG`.
///
/// Consecutive uppercase runs (acronyms like `VpcId`) are collapsed:
/// `VpcId` → `VI` (V from run start, I from next word).
pub fn camel_initials(key: &str) -> String {
    let mut initials = String::new();
    let mut prev_lower = false;

    for ch in key.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower || initials.is_empty() {
                initials.push(ch);
            }
            prev_lower = false;
        } else if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            prev_lower = true;
        }
    }

    if initials.is_empty() {
        // All-lowercase key (e.g. "subnet"): use first char uppercased.
        key.chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_default()
    } else {
        initials
    }
}

/// Look up the abbreviated form of `key`, or return `key` unchanged if not in the map.
fn abbrev_seg<'a>(key: &'a str, map: &'a BTreeMap<String, String>) -> &'a str {
    map.get(key).map(String::as_str).unwrap_or(key)
}

/// Build a path string by appending `segment` to `parent` with a `.` separator.
fn join_path(parent: &str, segment: &str) -> String {
    if parent.is_empty() {
        segment.to_string()
    } else {
        format!("{}.{}", parent, segment)
    }
}

// ---------------------------------------------------------------------------
// Value emission
// ---------------------------------------------------------------------------

/// Recursively emit `path=value` lines for `v`, writing to `out`.
///
/// Arrays that qualify for hybrid inline Schema-YAML are emitted as a compact
/// block instead of individual indexed path lines.
fn emit_value(v: &Value, path: &str, abbrev: &BTreeMap<String, String>, out: &mut String) {
    match v {
        // Omit empty / null values — absence implies null/empty by convention.
        Value::Null => {}
        Value::String(s) if s.is_empty() => {}
        Value::Array(arr) if arr.is_empty() => {}
        Value::Object(map) if map.is_empty() => {}

        Value::Bool(b) => emit_leaf(path, if *b { "true" } else { "false" }, out),
        Value::Number(n) => emit_leaf(path, &n.to_string(), out),

        Value::String(s) => emit_leaf(path, s, out),

        Value::Array(arr) => {
            // Hybrid: dense homogeneous list of objects → inline Schema-YAML block.
            if is_dense_object_array(arr) {
                emit_hybrid_block(arr, path, abbrev, out);
            } else {
                // Heterogeneous or sparse array: numeric index per element.
                for (i, item) in arr.iter().enumerate() {
                    let child_path = join_path(path, &i.to_string());
                    emit_value(item, &child_path, abbrev, out);
                }
            }
        }

        Value::Object(map) => {
            // Sort keys alphabetically for deterministic output.
            let mut entries: Vec<(&str, &Value)> =
                map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_by_key(|(k, _)| *k);

            for (k, child) in entries {
                let seg = abbrev_seg(k, abbrev);
                let child_path = join_path(path, seg);
                emit_value(child, &child_path, abbrev, out);
            }
        }
    }
}

/// Write a single `path=value\n` leaf line.
fn emit_leaf(path: &str, value: &str, out: &mut String) {
    out.push_str(path);
    out.push('=');
    out.push_str(value);
    out.push('\n');
}

// ---------------------------------------------------------------------------
// Hybrid inline Schema-YAML
// ---------------------------------------------------------------------------

/// Returns `true` if `arr` qualifies for inline Schema-YAML embedding:
/// - At least 2 elements (single-element arrays aren't worth the block overhead)
/// - Every element is an object
/// - Fill ratio ≥ `HYBRID_MIN_FILL`
fn is_dense_object_array(arr: &[Value]) -> bool {
    if arr.len() < 2 {
        return false;
    }
    let all_obj = arr.iter().all(|v| matches!(v, Value::Object(_)));
    if !all_obj {
        return false;
    }

    let rows: Vec<&Map<String, Value>> =
        arr.iter().filter_map(|v| v.as_object()).collect();
    let headers: BTreeSet<&str> =
        rows.iter().flat_map(|r| r.keys().map(String::as_str)).collect();
    let total = headers.len() * rows.len();
    if total == 0 {
        return false;
    }
    let filled: usize = rows.iter().map(|r| r.len()).sum();
    (filled as f64 / total as f64) >= HYBRID_MIN_FILL
}

/// Emit a dense array of objects as an indented Schema-YAML block rooted at `path`.
///
/// Output format:
/// ```text
/// path:
///   schema:[Col1, Col2, Col3]
///   data:
///   - [val1, val2, val3]
/// ```
fn emit_hybrid_block(
    arr: &[Value],
    path: &str,
    abbrev: &BTreeMap<String, String>,
    out: &mut String,
) {
    let rows: Vec<&Map<String, Value>> =
        arr.iter().filter_map(|v| v.as_object()).collect();

    // Union of all original keys (sorted), keeping original names for lookup.
    let orig_headers: Vec<String> = rows
        .iter()
        .flat_map(|r| r.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    // Display headers: abbreviated.
    let disp_headers: Vec<&str> = orig_headers
        .iter()
        .map(|k| abbrev_seg(k, abbrev))
        .collect();

    // `path:` anchor line.
    if !path.is_empty() {
        out.push_str(path);
        out.push_str(":\n");
    }

    out.push_str("  schema:[");
    out.push_str(&disp_headers.join(", "));
    out.push_str("]\n");
    out.push_str("  data:\n");

    for row in &rows {
        let values: Vec<String> = orig_headers
            .iter()
            .map(|orig_key| {
                match row.get(orig_key) {
                    None | Some(Value::Null) => "-".to_string(),
                    Some(v) => inline_scalar(v),
                }
            })
            .collect();
        out.push_str("  - [");
        out.push_str(&values.join(", "));
        out.push_str("]\n");
    }
}

/// Render a scalar value for use inside a hybrid schema row.
///
/// Arrays of scalars are joined with `, `; nested objects fall back to compact JSON.
fn inline_scalar(v: &Value) -> String {
    match v {
        Value::Null => "-".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if s.is_empty() => "-".to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) if arr.is_empty() => "-".to_string(),
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(inline_scalar).collect();
            parts.join(", ")
        }
        Value::Object(_) => serde_json::to_string(v).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------
// Tests
