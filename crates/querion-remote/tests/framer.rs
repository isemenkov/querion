use proptest::prelude::*;
use querion_remote::{FrameError, Framer, MAX_PACKET};

fn framed(payload: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(payload.len())
        .unwrap_or_else(|err| panic!("{err}"))
        .to_be_bytes()
        .to_vec();
    bytes.extend_from_slice(payload);
    bytes
}

fn drain(framer: &mut Framer) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(packet) = framer.next_packet().unwrap_or_else(|err| panic!("{err:?}")) {
        out.push(packet);
    }
    out
}

#[test]
fn joined_packets_come_out_one_by_one() {
    let mut framer = Framer::new();
    let mut bytes = framed(b"one");
    bytes.extend(framed(b"two"));
    framer.feed(&bytes);
    assert_eq!(drain(&mut framer), [b"one".to_vec(), b"two".to_vec()]);
}

#[test]
fn a_split_packet_waits_for_its_end() {
    let mut framer = Framer::new();
    let bytes = framed(b"hello");
    framer.feed(&bytes[..2]);
    assert_eq!(framer.next_packet(), Ok(None));
    framer.feed(&bytes[2..6]);
    assert_eq!(framer.next_packet(), Ok(None));
    framer.feed(&bytes[6..]);
    assert_eq!(framer.next_packet(), Ok(Some(b"hello".to_vec())));
    assert_eq!(framer.next_packet(), Ok(None));
}

#[test]
fn oversized_and_empty_lengths_are_refused() {
    let mut framer = Framer::new();
    framer.feed(&u32::try_from(MAX_PACKET + 1).unwrap().to_be_bytes());
    assert_eq!(
        framer.next_packet(),
        Err(FrameError::TooLarge(MAX_PACKET + 1))
    );
    let mut framer = Framer::new();
    framer.feed(&[0, 0, 0, 0]);
    assert_eq!(framer.next_packet(), Err(FrameError::Empty));
    let mut framer = Framer::new();
    framer.feed(&u32::try_from(MAX_PACKET).unwrap().to_be_bytes());
    assert_eq!(framer.next_packet(), Ok(None));
}

#[test]
fn the_limit_is_four_mebibytes() {
    let mut framer = Framer::new();
    framer.feed(&4_194_304_u32.to_be_bytes());
    assert_eq!(framer.next_packet(), Ok(None));
    let mut framer = Framer::new();
    framer.feed(&4_194_305_u32.to_be_bytes());
    assert_eq!(framer.next_packet(), Err(FrameError::TooLarge(4_194_305)));
}

#[test]
fn frame_errors_say_what_is_wrong() {
    assert_eq!(
        FrameError::TooLarge(4_194_305).to_string(),
        "sftp packet of 4194305 bytes is over 4194304"
    );
    assert_eq!(FrameError::Empty.to_string(), "empty sftp packet");
}

proptest! {
    #[test]
    fn any_split_gives_the_same_packets(
        payloads in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 1..40), 0..8),
        cuts in proptest::collection::vec(1usize..17, 0..40),
    ) {
        let stream: Vec<u8> = payloads.iter().flat_map(|p| framed(p)).collect();
        let mut framer = Framer::new();
        let mut out = Vec::new();
        let mut at = 0;
        for cut in cuts.iter().copied().chain(std::iter::repeat(17)) {
            if at >= stream.len() {
                break;
            }
            let end = (at + cut).min(stream.len());
            framer.feed(&stream[at..end]);
            at = end;
            out.extend(drain(&mut framer));
        }
        prop_assert_eq!(out, payloads);
    }
}
