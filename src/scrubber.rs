//! # Scrubber — ANSI Escape Sequence Sanitizer
//!
//! Many CLI tools write ANSI terminal control sequences into their stdout — color codes,
//! cursor movement, bold/underline formatting — which are harmless in a real terminal but
//! poison a JSON parser. This module strips them before the output reaches any downstream
//! parsing stage.
//!
//! ## What Gets Stripped
//!
//! | Sequence type        | Example bytes         | Purpose in terminal        |
//! |----------------------|-----------------------|----------------------------|
//! | CSI color/attribute  | `ESC [ 32 m`          | green foreground           |
//! | CSI cursor movement  | `ESC [ 2 A`           | move cursor up 2 lines     |
//! | CSI erase            | `ESC [ K`             | erase to end of line       |
//! | OSC (title, link)    | `ESC ] 0 ; text BEL`  | set terminal window title  |
//! | Bare ESC + letter    | `ESC c`               | terminal reset             |
//!
//! The regex is compiled once at startup via `once_cell::Lazy` — zero cost on subsequent calls.

use once_cell::sync::Lazy;
use regex::Regex;

/// Compiled ANSI escape sequence pattern, initialized exactly once.
///
/// Covers three families:
/// - `ESC [ <params> <letter>` — CSI sequences (colors, cursor, erase)
/// - `ESC ] <text> BEL|ST`    — OSC sequences (window title, hyperlinks)
/// - `ESC <letter>`            — two-byte sequences (reset, etc.)
static ANSI_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\x1B(\[[0-9;]*[A-Za-z]|\][^\x07\x1B]*(\x07|\x1B\\)|[A-Za-z])")
        .expect("invalid ANSI regex")
});

/// Removes all ANSI terminal escape sequences from `raw`, returning clean UTF-8 text.
///
/// This is a pure, allocation-producing function: it always returns an owned `String`.
/// When there are no escape sequences the regex engine still scans the input once,
/// so for very hot paths consider caching the result upstream.
///
/// # Example
/// ```rust
/// use tokensieve::scrubber::scrub;
/// let colored = "\x1B[32mOK\x1B[0m";
/// assert_eq!(scrub(colored), "OK");
/// ```
pub fn scrub(raw: &str) -> String {
    ANSI_RE.replace_all(raw, "").into_owned()
}

