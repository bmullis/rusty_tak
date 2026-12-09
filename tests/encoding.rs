use rusty_tak::encoding::{Reader, to_protobuf};
use std::io::{self, Read};

const XML: &[u8] = include_bytes!("fixtures/rt28a-event.xml");
const LIMIT: usize = 4096;

struct Chunks<'a>(&'a [u8], usize);
impl Read for Chunks<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(self.1).min(self.0.len());
        out[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

fn assert_event(xml: &[u8]) {
    let doc = roxmltree::Document::parse(std::str::from_utf8(xml).unwrap()).unwrap();
    assert_eq!(doc.root_element().attribute("uid"), Some("rt28a-synthetic"));
    let point = doc.descendants().find(|n| n.has_tag_name("point")).unwrap();
    assert_eq!(point.attribute("lat"), Some("35"));
    assert_eq!(point.attribute("lon"), Some("-110"));
    let unknown = doc
        .descendants()
        .find(|n| n.has_tag_name("unfamiliar"))
        .unwrap();
    assert_eq!(unknown.attribute("version"), Some("42"));
    assert_eq!(
        unknown.first_element_child().unwrap().attribute("value"),
        Some("a&b")
    );
}

#[test]
fn source_derived_golden_frame_and_every_split_preserve_xml_detail() {
    let golden = include_bytes!("fixtures/rt28a-event.pb");
    assert_eq!(to_protobuf(XML, LIMIT).unwrap(), golden);
    for chunk in 1..=golden.len() {
        let bytes = golden.repeat(2);
        let mut reader = Reader::new(Chunks(&bytes, chunk), LIMIT);
        reader.use_protobuf();
        assert_event(&reader.next_event().unwrap().unwrap());
        assert_event(&reader.next_event().unwrap().unwrap());
        assert!(reader.next_event().unwrap().is_none());
    }
}

#[test]
fn switch_retains_binary_read_ahead_and_xml_is_byte_exact() {
    let bytes = [
        b"<event/>".as_slice(),
        include_bytes!("fixtures/rt28a-event.pb"),
    ]
    .concat();
    let mut reader = Reader::new(bytes.as_slice(), LIMIT);
    assert_eq!(reader.next_event().unwrap().unwrap(), b"<event/>");
    reader.use_protobuf();
    assert_event(&reader.next_event().unwrap().unwrap());
}

#[test]
fn malformed_truncated_and_oversized_inputs_are_bounded() {
    for bytes in [
        vec![0],
        vec![0xbf],
        vec![0xbf, 0x80],
        vec![0xbf, 0],
        vec![0xbf, 0xff, 0xff, 0xff, 0xff, 0x10],
        vec![0xbf, 0x80, 0x80, 0x80, 0x80, 0x80],
        vec![0xbf, 0x81, 0x20], // 4097, rejected before body allocation/read
        vec![0xbf, 1, 0xff],    // malformed protobuf
        vec![0xbf, 2, 0x12],    // missing payload byte
    ] {
        let mut reader = Reader::new(bytes.as_slice(), LIMIT);
        reader.use_protobuf();
        assert!(reader.next_event().is_err(), "{bytes:02x?}");
    }
    let golden = include_bytes!("fixtures/rt28a-event.pb");
    for end in 1..golden.len() {
        let mut reader = Reader::new(&golden[..end], LIMIT);
        reader.use_protobuf();
        assert!(reader.next_event().is_err(), "truncated at {end}");
    }
    assert!(to_protobuf(XML, 100).is_err());
}

#[test]
fn rejects_xml_injection_and_xml_expansion_over_limit() {
    // A crafted xmlDetail is validated before being embedded in an event.
    let mut frame = include_bytes!("fixtures/rt28a-event.pb").to_vec();
    let needle = b"<contact";
    let start = frame
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap();
    frame[start..start + 8].copy_from_slice(b"</detail");
    let mut reader = Reader::new(frame.as_slice(), LIMIT);
    reader.use_protobuf();
    assert!(reader.next_event().is_err());
    let frame = to_protobuf(XML, LIMIT).unwrap();
    let mut reader = Reader::new(frame.as_slice(), frame.len());
    reader.use_protobuf();
    assert!(
        reader.next_event().is_err(),
        "decoded XML must also fit limit"
    );
}

#[test]
fn inherited_unknown_detail_namespaces_survive_conversion() {
    let xml = std::str::from_utf8(XML)
        .unwrap()
        .replace("<detail>", "<detail xmlns:u=\"urn:unfamiliar\">")
        .replace("<unfamiliar", "<u:unfamiliar")
        .replace("</unfamiliar>", "</u:unfamiliar>");
    let frame = to_protobuf(xml.as_bytes(), LIMIT).unwrap();
    let mut reader = Reader::new(frame.as_slice(), LIMIT);
    reader.use_protobuf();
    let output = reader.next_event().unwrap().unwrap();
    let doc = roxmltree::Document::parse(std::str::from_utf8(&output).unwrap()).unwrap();
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name(("urn:unfamiliar", "unfamiliar")))
    );
}
