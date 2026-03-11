use tokensieve::scrubber::scrub;

#[test]
fn strips_color_codes() {
    let input = "\x1B[32mhello\x1B[0m world";
    assert_eq!(scrub(input), "hello world");
}

#[test]
fn passthrough_plain() {
    let input = r#"{"key": "value"}"#;
    assert_eq!(scrub(input), input);
}

#[test]
fn strips_cursor_movement() {
    let input = "\x1B[2Ahello";
    assert_eq!(scrub(input), "hello");
}

#[test]
fn strips_osc_window_title() {
    let input = "\x1B]0;My Terminal\x07{\"status\": \"ok\"}";
    assert_eq!(scrub(input), "{\"status\": \"ok\"}");
}

#[test]
fn strips_bare_esc_letter() {
    let input = "\x1Bchello";
    assert_eq!(scrub(input), "hello");
}

#[test]
fn strips_multiple_sequences_in_one_string() {
    let input = "\x1B[1m\x1B[33mWARNING\x1B[0m: \x1B[32mok\x1B[0m";
    assert_eq!(scrub(input), "WARNING: ok");
}

#[test]
fn strips_bold_and_underline() {
    let input = "\x1B[1mbold\x1B[0m and \x1B[4munderline\x1B[0m";
    assert_eq!(scrub(input), "bold and underline");
}

#[test]
fn empty_string_returns_empty() {
    assert_eq!(scrub(""), "");
}
