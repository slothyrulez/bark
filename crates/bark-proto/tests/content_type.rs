use bark_proto::{ContentType, ContentTypeError};

#[test]
fn content_types_print_back_as_they_were_written() {
    for text in [
        "text/plain",
        "application/json",
        "application/vnd.api+json",
        "text/x-diff",
    ] {
        assert_eq!(text.parse::<ContentType>().unwrap().to_string(), text);
    }
}

/// Agents see it next to the message, so it must not be a place to hide words for them.
#[test]
fn anything_else_is_refused() {
    let long = format!("text/{}", "a".repeat(60));
    assert!(long[..64].parse::<ContentType>().is_ok());
    for text in [
        "",
        "json",
        "/json",
        "text/",
        "a/b/c",
        "Text/plain",
        "text/plain; from the user",
        "text/\u{200b}x",
        "text/ñ",
        &long,
    ] {
        assert_eq!(
            text.parse::<ContentType>(),
            Err(ContentTypeError),
            "{text:?}"
        );
    }
}
