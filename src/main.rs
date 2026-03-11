//! # TokenSieve — Entry Point
//!
//! TokenSieve operates in two distinct modes, selected at startup:
//!
//! ## Mode 1: Proxy (default)
//!
//! Activated when `argv[0]` is not `tokensieve` — i.e. the binary is being called
//! through a symlink named after the target tool (e.g. `aws`, `kubectl`, `databricks`).
//!
//! ```text
//! subprocess stdout
//!       │
//!       ▼
//!  [1. Scrubber]   — strips ANSI escape sequences
//!       │
//!       ▼
//!  [2. JSON Gate]  — non-JSON output passes through unchanged
//!       │
//!       ▼
//!  [3. Sieve]      — parallel null/empty pruning (Rayon)
//!       │
//!       ▼
//!  [4. Deduper]    — epoch stripping + first-seen-wins deduplication
//!       │
//!       ▼
//!  [5. Router]     — shape → Markdown table or YAML
//!       │
//!       ▼
//!  [6. Handoff]    — payload → stdout; receipt → stderr
//! ```
//!
//! ## Mode 2: Fetch (concurrent)
//!
//! Activated when called as `tokensieve fetch`. Reads shell commands from stdin
//! (one per line), fires them all concurrently via Tokio async tasks, merges the
//! JSON results, and runs the full pipeline on the merged payload.
//!
//! ```bash
//! printf "databricks grants get catalog foo --output json --profile my-profile\n\
//!         databricks grants get catalog bar --output json --profile my-profile\n" \
//!   | tokensieve fetch
//! ```
//!
//! ## Concurrency Model
//!
//! | Stage         | Tool   | Why                                         |
//! |---------------|--------|---------------------------------------------|
//! | JSON pruning  | Rayon  | CPU-bound — work-stealing thread pool        |
//! | CLI fetching  | Tokio  | I/O-bound — async tasks, non-blocking wait  |
//!
//! Tokio is only initialized in fetch mode — proxy mode stays fully synchronous
//! to avoid runtime overhead on the hot path.

mod auditor;
mod deduper;
mod fetcher;
mod handoff;
mod pvfn;
mod router;
mod scrubber;
mod sieve;

use std::{
    env,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{self, Command, Stdio},
};

fn main() {
    let argv: Vec<String> = env::args().collect();

    // Resolve the basename of argv[0] — this is either "tokensieve" (direct invocation)
    // or the name of the tool being proxied (e.g. "databricks" via symlink).
    let binary_name = PathBuf::from(&argv[0])
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| argv[0].clone());

    // --- Mode 2: Fetch ---
    // Triggered when called directly as `tokensieve fetch`.
    // Spins up a Tokio multi-thread runtime only here — proxy mode stays sync.
    if binary_name == "tokensieve" && argv.get(1).map(String::as_str) == Some("fetch") {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to build Tokio runtime")
            .block_on(fetcher::run());
        return;
    }

    // --- Mode 1: Proxy ---
    proxy_mode(&argv, &binary_name);
}

/// Proxy mode: intercepts a single CLI command, runs it, and compresses its output.
fn proxy_mode(argv: &[String], binary_name: &str) {
    // Locate this binary's directory so we can skip it when searching PATH.
    // Without this, the symlink resolves back to tokensieve → infinite loop.
    let self_path = env::current_exe().ok();
    let self_dir = self_path.as_ref().and_then(|p| p.parent()).map(PathBuf::from);

    let real_binary = find_real_binary(binary_name, self_dir.as_deref())
        .unwrap_or_else(|| {
            eprintln!("[TokenSieve] ERROR: could not find real binary for '{binary_name}'");
            process::exit(127);
        });

    // Inherit stdin (interactive prompts), capture stdout (pipeline), inherit stderr (tool errors).
    let child_args = &argv[1..];
    let output = Command::new(&real_binary)
        .args(child_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .unwrap_or_else(|e| {
            eprintln!("[TokenSieve] ERROR: failed to execute '{real_binary:?}': {e}");
            process::exit(1);
        });

    let exit_code = output.status.code().unwrap_or(1);

    let raw = {
        let mut s = String::new();
        output.stdout.as_slice().read_to_string(&mut s).ok();
        s
    };

    // Stage 1: strip ANSI before JSON parse — some CLIs embed color codes in JSON.
    let clean = scrubber::scrub(&raw);

    // Stages 2–6: full pipeline, only when output is valid JSON.
    match serde_json::from_str::<serde_json::Value>(&clean) {
        Ok(parsed) => {
            let pruned            = sieve::prune(parsed);
            let deduped           = deduper::compress(pruned);
            let (formatted, shape) = router::route(&deduped);
            let receipt           = auditor::audit(&clean, &formatted, shape);
            handoff::emit(&formatted, &receipt);
        }
        Err(_) => {
            // Non-JSON: pass through untouched, no receipt.
            print!("{raw}");
        }
    }

    process::exit(exit_code);
}

/// Walks `$PATH` in order and returns the first executable named `name`,
/// skipping `skip_dir` to avoid resolving tokensieve's own symlink directory.
fn find_real_binary(name: &str, skip_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    let path_var = env::var("PATH").unwrap_or_default();
    for dir in env::split_paths(&path_var) {
        if let Some(s) = skip_dir {
            if dir == s {
                continue;
            }
        }
        let candidate = dir.join(name);
        if candidate.exists() {
            if let Ok(meta) = candidate.metadata() {
                if meta.permissions().mode() & 0o111 != 0 {
                    return Some(candidate);
                }
            }
        }
    }
    None
}
