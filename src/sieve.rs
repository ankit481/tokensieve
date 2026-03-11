//! # Sieve — JSON Pruner
//!
//! Recursively removes fields that carry no information: nulls, empty strings,
//! empty arrays, and empty objects. Pruning is bottom-up — children are pruned
//! before parents, so entire subtrees collapse when all their children are empty.
//!
//! Additionally, long opaque base64 blobs (e.g. certificate data, kubeconfig)
//! are replaced with a `<base64 N chars>` placeholder — they are unreadable to
//! an LLM and are one of the largest token sinks in cloud API responses.
//!
//! ## Why no Rayon?
//!
//! The original implementation used Rayon for parallel pruning. In practice,
//! JSON pruning is memory-bound and completes in microseconds — the real
//! bottleneck is always network I/O (seconds). Rayon's thread pool overhead
//! exceeded the work being parallelized. A simple recursive function is faster
//! for any realistic API payload.

use serde_json::{Map, Value};

/// Strings longer than this that pass the base64 character check are replaced
/// with a compact placeholder. 200 chars raises the bar above JWTs, API keys,
/// and short IDs while catching all certificate/kubeconfig/token blobs.
/// The 92% alphanumeric + all-base64-chars gate handles the rest.
const BASE64_BLOB_MIN_LEN: usize = 200;

/// Returns `true` if `s` looks like an opaque base64 blob.
///
/// Criteria:
/// - Length ≥ `BASE64_BLOB_MIN_LEN`
/// - Every character is in the standard or URL-safe base64 alphabet (or `=` padding / newlines)
/// - At least 92% of characters are alphanumeric (rules out human-readable prose)
fn is_base64_blob(s: &str) -> bool {
    if s.len() < BASE64_BLOB_MIN_LEN {
        return false;
    }
    let alnum = s.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    let all_b64 = s.chars().all(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' | '=' | '-' | '_' | '\n' | '\r'));
    all_b64 && (alnum as f64 / s.len() as f64) >= 0.92
}

/// Recursively removes null, empty-string, empty-array, and empty-object values.
/// Also replaces opaque base64 blobs (≥200 chars, all base64 chars, ≥92% alnum)
/// with a compact `<base64 N chars>` placeholder — key name is not considered,
/// since the content gate is already specific enough and LLMs cannot use raw
/// base64 blobs regardless of which field they appear in.
///
/// Returns `Value::Null` when the entire input collapses to nothing after pruning.
pub fn prune(value: Value) -> Value {
    match value {
        Value::Null => Value::Null,

        Value::String(s) if s.is_empty() => Value::Null,

        Value::String(s) => {
            if is_base64_blob(&s) {
                Value::String(format!("<base64 {} chars>", s.len()))
            } else {
                Value::String(s)
            }
        }

        Value::Array(arr) => {
            let pruned: Vec<Value> = arr
                .into_iter()
                .map(prune)
                .filter(|v| !is_empty(v))
                .collect();
            if pruned.is_empty() { Value::Null } else { Value::Array(pruned) }
        }

        Value::Object(map) => {
            let pruned: Map<String, Value> = map
                .into_iter()
                .map(|(k, v)| (k, prune(v)))
                .filter(|(_, v)| !is_empty(v))
                .collect();
            if pruned.is_empty() { Value::Null } else { Value::Object(pruned) }
        }

        other => other,
    }
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

