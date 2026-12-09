use rusty_tak::CotReader;
use std::io::{self, Read};

const EVENT: &[u8] = br#"<event version="2.0" uid="rustytak-test-001"><point lat="35.0000" lon="-110.0000"/><detail><contact callsign="TEST-001"/><custom><![CDATA[</event>]]></custom></detail></event>"#;

#[test]
fn returns_the_original_event_at_every_split() {
    for split in 0..=EVENT.len() {
        let stream = EVENT[..split].chain(&EVENT[split..]);
        let frames = CotReader::new(stream)
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(frames, [EVENT], "split at byte {split}");
    }
}

#[test]
fn reads_concatenated_events_and_resets_the_budget_per_event() {
    let first = sized_event(rusty_tak::MAX_EVENT_BYTES);
    let second = b"<?xml version=\"1.0\"?>\n<event uid=\"next\"/>";
    let input = [first.as_slice(), second, b"\r\n", EVENT, b"\t"].concat();
    let mut reader = CotReader::new(input.as_slice());
    assert_eq!(reader.next().unwrap().unwrap(), first);
    assert_eq!(reader.next().unwrap().unwrap(), second);
    assert_eq!(reader.next().unwrap().unwrap(), EVENT);
    assert!(reader.next().is_none());
}

fn sized_event(size: usize) -> Vec<u8> {
    let mut event = b"<event>".to_vec();
    event.resize(size - b"</event>".len(), b'x');
    event.extend_from_slice(b"</event>");
    event
}

#[test]
fn rejects_an_event_one_byte_over_the_limit() {
    let oversized = sized_event(rusty_tak::MAX_EVENT_BYTES + 1);
    let mut reader = CotReader::new(oversized.as_slice());
    assert_eq!(
        reader.next().unwrap().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(reader.next().is_none());
}

#[test]
fn detects_an_unterminated_token_at_the_limit_without_waiting_for_more_input() {
    let mut prefix = b"<event attr=\"".to_vec();
    prefix.resize(rusty_tak::MAX_EVENT_BYTES, b'x');
    let mut reader = CotReader::new(prefix.as_slice().chain(OpenStream));
    assert_eq!(
        reader.next().unwrap().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

struct OpenStream;

impl Read for OpenStream {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("reader requested more input before returning a known outcome");
    }
}

#[test]
fn delivers_a_complete_event_while_the_connection_is_still_open() {
    let mut reader = CotReader::new(EVENT.chain(OpenStream));
    assert_eq!(reader.next().unwrap().unwrap(), EVENT);
}

#[test]
fn distinguishes_clean_eof_from_a_truncated_or_misnested_frame() {
    assert!(CotReader::new(&b" \r\n\t"[..]).next().is_none());
    for invalid in [
        b"<event><detail/>".as_slice(),
        b"<event><detail></event>",
        b"<other/>",
        b"</event>",
    ] {
        let mut reader = CotReader::new(invalid);
        assert!(reader.next().unwrap().is_err());
        assert!(reader.next().is_none());
    }
}
