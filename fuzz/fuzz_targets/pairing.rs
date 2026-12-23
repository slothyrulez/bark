//! What a stranger can say to a machine that has invited somebody, and what an answer can be.
#![no_main]

use bark_proto::{Introduction, PairingRequest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|json: &[u8]| {
    if let Ok(request) = PairingRequest::decode(json) {
        assert_eq!(request.encode().as_slice(), json, "it has one encoding");
        let _ = request.from.verify(&[1; 32], &[2; 32]);
    }
    if let Ok(introduction) = Introduction::decode(json) {
        assert_eq!(introduction.encode(), json, "it has one encoding");
    }
});
