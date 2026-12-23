//! Raw bytes as they come from the other machine. How they are cut into pieces must not matter.
#![no_main]

use bark_proto::{Frame, FrameError, FrameReader};
use libfuzzer_sys::fuzz_target;

fn read(pieces: &mut dyn Iterator<Item = &[u8]>) -> (Vec<Frame>, Result<(), FrameError>) {
    let mut reader = FrameReader::default();
    let mut frames = Vec::new();
    for piece in pieces {
        reader.push(piece);
        loop {
            match reader.next_frame() {
                Ok(Some(frame)) => frames.push(frame),
                Ok(None) => break,
                Err(error) => return (frames, Err(error)),
            }
        }
    }
    (frames, reader.finish())
}

fuzz_target!(|input: &[u8]| {
    let Some((size, bytes)) = input.split_first() else {
        return;
    };
    let whole = read(&mut std::iter::once(bytes));
    let cut = read(&mut bytes.chunks(usize::from(*size).max(1)));
    assert_eq!(whole, cut);
});
