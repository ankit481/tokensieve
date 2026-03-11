//! # Auditor — BPE Token Counter and Receipt Generator
//!
//! The auditor closes the feedback loop: after the pipeline has compressed the JSON,
//! it mathematically verifies *how much* was saved by counting tokens in both the
//! original and compressed representations using the same BPE tokenizer that OpenAI
//! and Anthropic models use internally.
//!
//! ## Why cl100k_base?
//!
//! `cl100k_base` is the BPE vocabulary used by GPT-4, GPT-3.5-turbo, and is very
//! close to the vocabulary used by Claude models. It gives us an accurate,
//! model-agnostic estimate of real context-window consumption. The tokenizer runs
//! fully offline — no network call, no API round-trip.
//!
//! ## Fallback Behavior
//!
//! If the BPE encoder fails to initialize (extremely rare; only happens with a
//! corrupted binary), the auditor falls back to `byte_length / 4`, which is the
//! standard rough estimate (English text averages ~4 bytes per token). The receipt
//! still emits — it just may be slightly off.
//!
//! ## Receipt Format
//!
//! The receipt is written to **stderr**, not stdout. This is intentional:
//! - stdout carries the payload the agent reads and acts on.
//! - stderr carries observability information for humans and logging systems.
//!
//! ```text
//! [TokenSieve] Original: 1234 tok | Compressed: 456 tok | Saved: 778 (63.1%) | Shape: MarkdownTable
//! ```

use tiktoken_rs::cl100k_base;

/// Counts the number of BPE tokens in `text` using the cl100k_base vocabulary.
///
/// Falls back to `text.len() / 4` if the encoder cannot be initialized.
pub fn count_tokens(text: &str) -> usize {
    match cl100k_base() {
        Ok(bpe) => bpe.encode_with_special_tokens(text).len(),
        Err(_) => text.len() / 4, // ~4 bytes/token for English text
    }
}

/// Computes token savings between `original` and `compressed` and formats a receipt string.
///
/// # Arguments
/// - `original`   — the raw, scrubbed (ANSI-free) JSON string before pruning/formatting
/// - `compressed` — the final output string after the full pipeline
/// - `shape`      — the format label from the router (`"YAML"` or `"MarkdownTable"`)
///
/// # Returns
/// A single-line string suitable for writing to stderr.
pub fn audit(original: &str, compressed: &str, shape: &str) -> String {
    let orig_tok = count_tokens(original);
    let comp_tok = count_tokens(compressed);
    let saved = orig_tok.saturating_sub(comp_tok);
    let pct = if orig_tok > 0 {
        (saved as f64 / orig_tok as f64) * 100.0
    } else {
        0.0
    };
    format!(
        "[TokenSieve] Original: {orig_tok} tok | Compressed: {comp_tok} tok | Saved: {saved} ({pct:.1}%) | Shape: {shape}"
    )
}

