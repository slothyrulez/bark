use bark_proto::is_invisible;

#[test]
fn a_character_that_nobody_sees_is_told_from_one_that_is_seen() {
    // A soft hyphen, no width at all, right to left, what makes an emoji of a sign, and a hidden letter `A`.
    for char in ['\u{ad}', '\u{200b}', '\u{202e}', '\u{fe0f}', '\u{e0041}'] {
        assert!(is_invisible(char), "{}", char.escape_unicode());
    }
    // A space and the end of a line are not in it: whoever looks sees that something is there.
    for char in ['a', 'é', '字', '🦀', ' ', '\n', '\u{a0}', '-'] {
        assert!(!is_invisible(char), "{}", char.escape_unicode());
    }
}
