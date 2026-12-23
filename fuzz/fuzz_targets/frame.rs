//! One frame. The input is its JSON and the length is added here, so that a change to the input
//! still reaches the decoder behind the length.
#![no_main]

use bark_proto::{Frame, FrameReader};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|json: &[u8]| {
    let mut bytes = (json.len() as u32).to_be_bytes().to_vec();
    bytes.extend(json);
    let mut reader = FrameReader::default();
    reader.push(&bytes);

    let Ok(frame) = reader.next_frame() else {
        return;
    };
    let frame = frame.expect("the frame is complete");
    assert_eq!(frame.encode().unwrap(), bytes, "a frame has one encoding");
    reader.finish().unwrap();
    if let Frame::Message { signed, .. } = frame {
        let _ = signed.verify();
    }
});
