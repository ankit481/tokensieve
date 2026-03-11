//! # Handoff — Split Output Emitter
//!
//! This module is intentionally minimal. Its only job is to separate signal from noise:
//!
//! - **stdout** receives the compressed, agent-readable payload.
//!   The AI agent reads stdout as if it were talking directly to the real binary.
//!
//! - **stderr** receives the token-savings receipt.
//!   Claude Code, agentic shells, and CI systems conventionally treat stderr as
//!   observability output. The agent ignores it; humans and logs capture it.
//!
//! Keeping this logic isolated means the split behavior is easy to audit, test,
//! or change (e.g. writing the receipt to a log file instead) without touching
//! the rest of the pipeline.

use std::io::Write;

/// Writes `payload` to stdout and `receipt` to stderr.
///
/// `stdout` is explicitly flushed before `receipt` is written to stderr to ensure
/// the payload arrives at the agent before the diagnostic line appears in any
/// interleaved terminal output.
pub fn emit(payload: &str, receipt: &str) {
    print!("{payload}");
    std::io::stdout().flush().ok();
    eprintln!("{receipt}");
}
