//! Fuzzing starts from real frames. This notices when a change to the format makes them old.

use std::path::Path;

use bark_proto::{Frame, FrameReader, Introduction, PairingRequest};

fn seeds(target: &str) -> Vec<(String, Vec<u8>)> {
    // Not from `env!`: a test that was built in another working copy, into the same target folder, would look there.
    let own = std::env::var_os("CARGO_MANIFEST_DIR").unwrap();
    let folder = Path::new(&own).join("../../fuzz/seeds").join(target);
    let seeds: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path())
        .map(|path| (path.display().to_string(), std::fs::read(path).unwrap()))
        .collect();
    assert!(!seeds.is_empty());
    seeds
}

fn kind(frame: &Frame) -> &'static str {
    match frame {
        Frame::Message { signed, .. } => {
            signed.clone().verify().unwrap();
            "message"
        }
        Frame::Accepted { .. } => "accepted",
        Frame::Refused { .. } => "refused",
        Frame::Receipt { .. } => "receipt",
        Frame::Confirmed { .. } => "confirmed",
        Frame::Who {} => "who",
        Frame::Sessions { .. } => "sessions",
    }
}

#[test]
fn every_kind_of_frame_is_a_seed() {
    let mut kinds: Vec<_> = seeds("frame")
        .iter()
        .map(|(path, json)| {
            let mut reader = FrameReader::default();
            reader.push(&(json.len() as u32).to_be_bytes());
            reader.push(json);
            let frame = reader.next_frame();
            kind(
                &frame
                    .unwrap_or_else(|error| panic!("{path}: {error}"))
                    .unwrap(),
            )
        })
        .collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(
        kinds,
        [
            "accepted",
            "confirmed",
            "message",
            "receipt",
            "refused",
            "sessions",
            "who"
        ]
    );
}

/// So that the fuzzer starts from a chain, and checks that each hop was written to the next.
#[test]
fn a_chain_of_forwards_is_a_seed() {
    let deepest = seeds("frame")
        .iter()
        .filter_map(|(_, json)| {
            let mut reader = FrameReader::default();
            reader.push(&(json.len() as u32).to_be_bytes());
            reader.push(json);
            match reader.next_frame() {
                Ok(Some(Frame::Message { signed, .. })) => Some(signed.hops()),
                _ => None,
            }
        })
        .max();
    assert_eq!(deepest, Some(2));
}

/// The first byte is the size of the pieces, not part of the stream.
#[test]
fn every_stream_seed_holds_several_frames() {
    for (path, input) in seeds("stream") {
        let mut reader = FrameReader::default();
        reader.push(&input[1..]);
        let mut frames = 0;
        while let Some(frame) = reader
            .next_frame()
            .unwrap_or_else(|e| panic!("{path}: {e}"))
        {
            kind(&frame);
            frames += 1;
        }
        reader.finish().unwrap();
        assert!(frames > 1, "{path}");
    }
}

#[test]
fn a_request_to_pair_and_an_answer_are_seeds() {
    let seeds = seeds("pairing");
    let decodes = |is: fn(&[u8]) -> bool| seeds.iter().filter(|(_, json)| is(json)).count();
    assert_eq!(decodes(|json| PairingRequest::decode(json).is_ok()), 1);
    assert_eq!(decodes(|json| Introduction::decode(json).is_ok()), 1);
    assert_eq!(seeds.len(), 2);
}
