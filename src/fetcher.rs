//! # Fetcher — Concurrent Multi-Command Executor
//!
//! Implements `tokensieve fetch` mode: reads shell commands from stdin (one per line),
//! fires them all concurrently via a Tokio multi-threaded runtime, merges the JSON
//! results into a single array, and runs the full pipeline on the merged payload.
//!
//! ## Why Tokio here and Rayon in the Sieve?
//!
//! | Work type       | Bottleneck   | Right tool                  |
//! |-----------------|-------------|-----------------------------|
//! | JSON pruning    | CPU-bound    | Rayon (work-stealing pool)  |
//! | API/CLI calls   | I/O-bound    | Tokio (async, non-blocking) |
//!
//! Each `databricks grants get` call blocks on a HTTPS round trip (~1-2s).
//! Rayon would still block OS threads waiting on I/O — wasting them.
//! Tokio suspends tasks at the await point and parks the thread for other work,
//! so 16 network calls complete in the time of the slowest single call.
//!
//! ## Usage
//!
//! ```bash
//! printf "databricks grants get catalog prod_catalog --output json --profile my-profile\n\
//!         databricks grants get catalog staging_catalog --output json --profile my-profile\n" \
//!   | tokensieve fetch
//! ```
//!
//! ## Output
//!
//! A single compressed payload on stdout (YAML or Markdown table) containing all
//! results, plus a receipt on stderr showing wall-clock fetch time and token savings.
//!
//! ```text
//! [TokenSieve] Fetched 8 commands in 2.1s (parallel) | Original: 5102 tok | Compressed: 1643 tok | Saved: 3459 (67.8%) | Shape: YAML
//! ```

use crate::{auditor, deduper, handoff, router, scrubber, sieve};
use serde_json::Value;
use std::io::{self, BufRead};
use std::process::Stdio;
use std::time::Instant;
use tokio::process::Command as TokioCommand;

/// Entry point for `tokensieve fetch` mode.
///
/// Reads one shell command per line from stdin, executes all concurrently,
/// merges JSON results into an array, runs the full compression pipeline,
/// and emits to stdout/stderr via [`handoff::emit`].
pub async fn run() {
    let start = Instant::now();

    // Collect commands from stdin — one shell command string per line.
    let commands: Vec<String> = io::stdin()
        .lock()
        .lines()
        .filter_map(|l| l.ok())
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();

    let n = commands.len();
    if n == 0 {
        eprintln!("[TokenSieve] fetch: no commands received on stdin");
        return;
    }

    // Spawn one async task per command. Tokio's multi-thread runtime distributes
    // these across OS threads; each task suspends at .await while waiting on I/O,
    // freeing its thread for other tasks. All n commands run concurrently.
    let mut join_set = tokio::task::JoinSet::new();
    for cmd in commands {
        join_set.spawn(async move { run_one(cmd).await });
    }

    // Collect results as they complete — order is non-deterministic (first done,
    // first collected), but all tasks are awaited before we proceed.
    let mut results: Vec<Value> = Vec::new();
    while let Some(outcome) = join_set.join_next().await {
        match outcome {
            Ok(Some(val)) => results.push(val),
            Ok(None) => {} // command failed or returned non-JSON — skip silently
            Err(e) => eprintln!("[TokenSieve] task join error: {e}"),
        }
    }

    let elapsed = start.elapsed();

    if results.is_empty() {
        eprintln!("[TokenSieve] fetch: all {n} commands returned non-JSON or failed");
        return;
    }

    // Merge all results into a single JSON array and run the full pipeline.
    let merged = Value::Array(results);
    let original = merged.to_string();

    let pruned  = sieve::prune(merged);
    let deduped = deduper::compress(pruned);
    let (formatted, shape) = router::route(&deduped);

    let orig_tok = auditor::count_tokens(&original);
    let comp_tok = auditor::count_tokens(&formatted);
    let saved = orig_tok.saturating_sub(comp_tok);
    let pct = if orig_tok > 0 {
        (saved as f64 / orig_tok as f64) * 100.0
    } else {
        0.0
    };

    let receipt = format!(
        "[TokenSieve] Fetched {n} commands in {:.1}s (parallel) | Original: {orig_tok} tok | Compressed: {comp_tok} tok | Saved: {saved} ({pct:.1}%) | Shape: {shape}",
        elapsed.as_secs_f64()
    );

    handoff::emit(&formatted, &receipt);
}

/// Executes a single shell command string concurrently and returns parsed JSON,
/// or `None` if the command fails or its output is not valid JSON.
///
/// The command string is split on whitespace — quoted arguments with internal
/// spaces are not supported (use a wrapper script for those cases).
async fn run_one(cmd_str: String) -> Option<Value> {
    let parts: Vec<&str> = cmd_str.split_whitespace().collect();
    if parts.is_empty() {
        return None;
    }
    let (prog, args) = (parts[0], &parts[1..]);

    let output = TokioCommand::new(prog)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null()) // suppress individual command stderr; errors surface via None
        .output()
        .await
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let clean = scrubber::scrub(&stdout);
    serde_json::from_str::<Value>(&clean).ok()
}
