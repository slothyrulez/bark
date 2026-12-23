use bark_proto::{Address, AddressError, NameError, SessionAddress, Wildcard};

fn parse(text: &str) -> Result<Address, AddressError> {
    text.parse()
}

#[test]
fn addresses_print_back_as_they_were_written() {
    for text in ["api", "api@nook", "*", "*@nook", "*@*"] {
        assert_eq!(parse(text).unwrap().to_string(), text);
    }
}

#[test]
fn a_session_address_names_a_session_here_or_on_a_machine() {
    let here = SessionAddress {
        session: "api".parse().unwrap(),
        machine: None,
    };
    let there = SessionAddress {
        session: "api".parse().unwrap(),
        machine: Some("nook".parse().unwrap()),
    };
    assert_eq!(parse("api"), Ok(Address::Session(here)));
    assert_eq!(parse("api@nook"), Ok(Address::Session(there)));
}

#[test]
fn a_wildcard_is_never_a_session() {
    assert_eq!(parse("*"), Ok(Address::Wildcard(Wildcard::Here)));
    assert_eq!(
        parse("*@nook"),
        Ok(Address::Wildcard(Wildcard::Machine(
            "nook".parse().unwrap()
        )))
    );
    assert_eq!(parse("*@*"), Ok(Address::Wildcard(Wildcard::Everywhere)));
    for text in ["*", "*@nook", "*@*"] {
        assert!(text.parse::<SessionAddress>().is_err(), "{text}");
    }
}

#[test]
fn a_session_on_every_machine_is_not_an_address() {
    assert_eq!(
        parse("api@*"),
        Err(AddressError::Machine(NameError::Start('*')))
    );
}

#[test]
fn a_broken_part_is_named_in_the_error() {
    assert_eq!(parse(""), Err(AddressError::Session(NameError::Empty)));
    assert_eq!(parse("@nook"), Err(AddressError::Session(NameError::Empty)));
    assert_eq!(parse("api@"), Err(AddressError::Machine(NameError::Empty)));
    assert_eq!(parse("*@"), Err(AddressError::Machine(NameError::Empty)));
    assert_eq!(
        parse("*x"),
        Err(AddressError::Session(NameError::Start('*')))
    );
    assert_eq!(
        parse("api@nook@attic"),
        Err(AddressError::Machine(NameError::Character('@')))
    );
    assert_eq!(
        parse("api nook"),
        Err(AddressError::Session(NameError::Character(' ')))
    );
    // Fullwidth and small forms of the separator.
    assert_eq!(
        parse("api\u{ff20}nook"),
        Err(AddressError::Session(NameError::Character('\u{ff20}')))
    );
    assert_eq!(
        parse("api\u{fe6b}nook"),
        Err(AddressError::Session(NameError::Character('\u{fe6b}')))
    );
}

#[test]
fn a_session_address_travels_as_text_and_a_plain_name_is_one_here() {
    let address: SessionAddress = serde_json::from_str("\"web@laptop\"").unwrap();
    assert_eq!(serde_json::to_string(&address).unwrap(), "\"web@laptop\"");
    // What an older program sends.
    let name: SessionAddress = serde_json::from_str("\"web\"").unwrap();
    assert_eq!(name.machine, None);
    let wrong = serde_json::from_str::<SessionAddress>("\"*@laptop\"");
    assert!(wrong.is_err());
}
