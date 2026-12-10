//! Opt-in TAK version 1 streaming. XML-only listeners keep their original bytes.
//! Contract: TAK Product Center Server 5.7-RELEASE-14 (see RT-28a evidence).
use crate::{CotReader, tak_proto::*};
use prost::Message;
use std::io::{self, BufReader, Read};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

enum Input<R> {
    Xml(CotReader<R>),
    Proto(BufReader<R>),
}

/// Keeps XML read-ahead when negotiation and binary data share a TLS read.
pub struct Reader<R> {
    input: Option<Input<R>>,
    limit: usize,
}

impl<R: Read> Reader<R> {
    pub fn new(input: R, limit: usize) -> Self {
        Self {
            input: Some(Input::Xml(CotReader::with_limit(input, limit))),
            limit,
        }
    }

    pub fn use_protobuf(&mut self) {
        self.input = self.input.take().map(|input| match input {
            Input::Xml(xml) => Input::Proto(xml.into_buffered()),
            other => other,
        });
    }

    pub fn next_event(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.next_event_with_timing(|_| {})
    }

    /// Report frame start/completion even for buffered frames and control-only
    /// protobuf messages. Idle transport time must not consume a frame budget.
    pub(crate) fn next_event_with_timing(
        &mut self,
        mut on_frame: impl FnMut(bool),
    ) -> io::Result<Option<Vec<u8>>> {
        match self.input.as_mut().unwrap() {
            Input::Xml(xml) => {
                let result = xml.next_with_frame_start(|| on_frame(true)).transpose();
                if result.is_ok() {
                    on_frame(false);
                }
                result
            }
            Input::Proto(input) => loop {
                let Some(payload) = read_payload(input, self.limit, || on_frame(true))? else {
                    return Ok(None);
                };
                let message = TakMessage::decode(payload.as_slice()).map_err(invalid)?;
                on_frame(false);
                if let Some(event) = message.cot_event {
                    return to_xml(event, self.limit).map(Some);
                }
                // A control-only TakMessage carries no event to relay.
            },
        }
    }
}

fn read_payload(
    input: &mut impl Read,
    limit: usize,
    on_start: impl FnOnce(),
) -> io::Result<Option<Vec<u8>>> {
    let mut byte = [0];
    if input.read(&mut byte)? == 0 {
        return Ok(None);
    }
    on_start();
    if byte[0] != 0xbf {
        return Err(invalid("expected TAK stream magic 0xbf"));
    }
    let mut length = 0u32;
    for index in 0..5 {
        input.read_exact(&mut byte)?;
        let b = byte[0];
        if index == 4 && b > 15 {
            return Err(invalid("TAK length varint overflow"));
        }
        length |= u32::from(b & 127) << (index * 7);
        if b & 128 == 0 {
            let length = length as usize;
            if length == 0 || length > limit {
                return Err(invalid(
                    "TAK payload exceeds configured byte limit or is empty",
                ));
            }
            let mut payload = vec![0; length];
            input.read_exact(&mut payload)?;
            return Ok(Some(payload));
        }
    }
    Err(invalid("unterminated TAK length"))
}

fn parse(xml: &str) -> io::Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(xml).map_err(invalid)
}

fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> io::Result<&'a str> {
    node.attribute(name)
        .ok_or_else(|| invalid(format!("missing CoT {name}")))
}

fn millis(value: &str) -> io::Result<u64> {
    let nanos = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(invalid)?
        .unix_timestamp_nanos();
    u64::try_from(nanos / 1_000_000).map_err(invalid)
}

fn stamp(value: u64) -> io::Result<String> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value) * 1_000_000)
        .map_err(invalid)?
        .format(&Rfc3339)
        .map_err(invalid)
}

fn escape(value: &str) -> String {
    quick_xml::escape::escape(value).into_owned()
}

// xmlDetail has no enclosing XML namespace context. Carry declarations inherited
// from event/detail onto each child element, while retaining its original bytes.
pub(crate) fn detail_fragment(
    node: roxmltree::Node<'_, '_>,
    text: &str,
    limit: usize,
) -> io::Result<String> {
    let mut result = String::new();
    for child in node.children() {
        let source = &text[child.range()];
        if !child.is_element() {
            result.push_str(source);
            if result.len() > limit {
                return Err(invalid("detail exceeds configured byte limit"));
            }
            continue;
        }
        let mut reader = quick_xml::Reader::from_str(source);
        let tag = match reader.read_event().map_err(invalid)? {
            quick_xml::events::Event::Start(tag) | quick_xml::events::Event::Empty(tag) => tag,
            _ => return Err(invalid("expected detail child element")),
        };
        let declared = tag
            .attributes()
            .map(|a| a.map(|a| a.key.as_ref().to_vec()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(invalid)?;
        let split = 1 + tag.name().as_ref().len();
        result.push_str(&source[..split]);
        for ns in child.namespaces() {
            if ns.name() == Some("xml") {
                continue;
            }
            let key = ns
                .name()
                .map_or_else(|| "xmlns".to_owned(), |p| format!("xmlns:{p}"));
            if !declared.iter().any(|a| a == key.as_bytes()) {
                result.push_str(&format!(" {key}=\"{}\"", escape(ns.uri())));
                if result.len() > limit {
                    return Err(invalid("detail exceeds configured byte limit"));
                }
            }
        }
        result.push_str(&source[split..]);
        if result.len() > limit {
            return Err(invalid("detail exceeds configured byte limit"));
        }
    }
    Ok(result)
}

/// All detail children stay in xmlDetail, as permitted by the pinned schema.
/// Existing XML recipients never pass through this conversion.
pub fn to_protobuf(xml: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    let event = event_from_xml(xml, limit)?;
    let message = TakMessage {
        cot_event: Some(event),
        ..Default::default()
    };
    let length = message.encoded_len();
    if length > limit || length > u32::MAX as usize {
        return Err(invalid("TAK payload exceeds configured byte limit"));
    }
    let mut frame = vec![0xbf];
    let mut remaining = length;
    while remaining >= 128 {
        frame.push((remaining as u8 & 127) | 128);
        remaining >>= 7;
    }
    frame.push(remaining as u8);
    message.encode(&mut frame).map_err(invalid)?;
    Ok(frame)
}

pub(crate) fn event_from_xml(xml: &[u8], limit: usize) -> io::Result<CotEvent> {
    if xml.len() > limit {
        return Err(invalid("CoT exceeds configured byte limit"));
    }
    let text = std::str::from_utf8(xml).map_err(invalid)?;
    let doc = parse(text)?;
    let root = doc.root_element();
    if !root.has_tag_name("event") {
        return Err(invalid("expected event"));
    }
    let point = root
        .children()
        .find(|n| n.has_tag_name("point"))
        .ok_or_else(|| invalid("missing point"))?;
    let number = |name| -> io::Result<f64> {
        let value: f64 = attr(point, name)?.parse().map_err(invalid)?;
        if !value.is_finite() {
            return Err(invalid("nonfinite point"));
        }
        Ok(value)
    };
    let detail = root
        .children()
        .find(|n| n.has_tag_name("detail"))
        .map(|n| {
            detail_fragment(n, text, limit).map(|xml_detail| Detail {
                xml_detail,
                ..Default::default()
            })
        })
        .transpose()?;
    let event = CotEvent {
        r#type: attr(root, "type")?.into(),
        uid: attr(root, "uid")?.into(),
        how: attr(root, "how")?.into(),
        send_time: millis(attr(root, "time")?)?,
        start_time: millis(attr(root, "start")?)?,
        stale_time: millis(attr(root, "stale")?)?,
        lat: number("lat")?,
        lon: number("lon")?,
        hae: number("hae")?,
        ce: number("ce")?,
        le: number("le")?,
        access: root.attribute("access").unwrap_or_default().into(),
        qos: root.attribute("qos").unwrap_or_default().into(),
        opex: root.attribute("opex").unwrap_or_default().into(),
        caveat: root.attribute("caveat").unwrap_or_default().into(),
        releaseable_to: root.attribute("releaseableTo").unwrap_or_default().into(),
        detail,
    };
    Ok(event)
}

pub(crate) fn to_xml(event: CotEvent, limit: usize) -> io::Result<Vec<u8>> {
    if [event.lat, event.lon, event.hae, event.ce, event.le]
        .iter()
        .any(|v| !v.is_finite())
    {
        return Err(invalid("nonfinite point"));
    }
    let mut xml = format!(
        "<event version=\"2.0\" uid=\"{}\" type=\"{}\" how=\"{}\" time=\"{}\" start=\"{}\" stale=\"{}\"",
        escape(&event.uid),
        escape(&event.r#type),
        escape(&event.how),
        stamp(event.send_time)?,
        stamp(event.start_time)?,
        stamp(event.stale_time)?
    );
    for (key, value) in [
        ("access", event.access),
        ("qos", event.qos),
        ("opex", event.opex),
        ("caveat", event.caveat),
        ("releaseableTo", event.releaseable_to),
    ] {
        if !value.is_empty() {
            xml.push_str(&format!(" {key}=\"{}\"", escape(&value)));
        }
    }
    xml.push_str(&format!(
        "><point lat=\"{}\" lon=\"{}\" hae=\"{}\" ce=\"{}\" le=\"{}\"/><detail>",
        event.lat, event.lon, event.hae, event.ce, event.le
    ));
    if let Some(detail) = event.detail {
        // Validate the fragment as its own root so it cannot close/inject events.
        let wrapped = format!("<detail>{}</detail>", detail.xml_detail);
        let doc = parse(&wrapped)?;
        xml.push_str(&detail.xml_detail);
        let mut element = |name: &str, attrs: &[(&str, String)]| {
            if doc.root_element().children().any(|n| n.has_tag_name(name)) {
                return;
            }
            xml.push('<');
            xml.push_str(name);
            for (key, value) in attrs {
                xml.push_str(&format!(" {key}=\"{}\"", escape(value)));
            }
            xml.push_str("/>");
        };
        if let Some(v) = detail.contact {
            element(
                "contact",
                &[("endpoint", v.endpoint), ("callsign", v.callsign)],
            );
        }
        if let Some(v) = detail.group {
            element("__group", &[("name", v.name), ("role", v.role)]);
        }
        if let Some(v) = detail.precision_location {
            element(
                "precisionlocation",
                &[("geopointsrc", v.geopointsrc), ("altsrc", v.altsrc)],
            );
        }
        if let Some(v) = detail.status {
            element("status", &[("battery", v.battery.to_string())]);
        }
        if let Some(v) = detail.takv {
            element(
                "takv",
                &[
                    ("device", v.device),
                    ("platform", v.platform),
                    ("os", v.os),
                    ("version", v.version),
                ],
            );
        }
        if let Some(v) = detail.track {
            element(
                "track",
                &[
                    ("speed", v.speed.to_string()),
                    ("course", v.course.to_string()),
                ],
            );
        }
    }
    xml.push_str("</detail></event>");
    if xml.len() > limit {
        return Err(invalid("decoded CoT exceeds configured byte limit"));
    }
    // Reject invalid XML characters introduced through protobuf string fields too.
    parse(&xml)?;
    Ok(xml.into_bytes())
}

/// Recognize only the direct control path, never an unfamiliar nested detail.
pub(crate) fn request(xml: &[u8]) -> io::Result<Option<bool>> {
    let text = std::str::from_utf8(xml).map_err(invalid)?;
    let doc = parse(text)?;
    let root = doc.root_element();
    if root.attribute("type") != Some("t-x-takp-q") {
        return Ok(None);
    }
    fn child<'a, 'b>(node: roxmltree::Node<'a, 'b>, name: &str) -> Option<roxmltree::Node<'a, 'b>> {
        node.children().find(|n| n.has_tag_name(name))
    }
    let version = child(root, "detail")
        .and_then(|n| child(n, "TakControl"))
        .and_then(|n| child(n, "TakRequest"))
        .and_then(|n| n.attribute("version"));
    Ok(Some(version == Some("1")))
}

pub(crate) fn control(uid: &str, supported: Option<bool>) -> Vec<u8> {
    let now = OffsetDateTime::now_utc();
    let time = now.format(&Rfc3339).unwrap();
    let stale = (now + time::Duration::seconds(60))
        .format(&Rfc3339)
        .unwrap();
    let (kind, detail) = match supported {
        None => ("v", "<TakProtocolSupport version=\"1\"/>".to_owned()),
        Some(value) => ("r", format!("<TakResponse status=\"{value}\"/>")),
    };
    format!("<event version=\"2.0\" uid=\"{uid}\" type=\"t-x-takp-{kind}\" time=\"{time}\" start=\"{time}\" stale=\"{stale}\" how=\"m-g\"><point lat=\"0\" lon=\"0\" hae=\"0\" ce=\"999999\" le=\"999999\"/><detail><TakControl>{detail}</TakControl></detail></event>").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_details_merge_without_overriding_opaque_xml() {
        let xml = to_xml(
            CotEvent {
                uid: "synthetic<&\"".into(),
                detail: Some(Detail {
                    xml_detail: "<contact callsign=\"opaque\"/><unknown/>".into(),
                    contact: Some(Contact {
                        callsign: "typed".into(),
                        ..Default::default()
                    }),
                    group: Some(Group {
                        name: "Blue".into(),
                        role: "Team Member".into(),
                    }),
                    precision_location: Some(PrecisionLocation {
                        geopointsrc: "GPS".into(),
                        altsrc: "GPS".into(),
                    }),
                    status: Some(Status { battery: 75 }),
                    takv: Some(Takv {
                        device: "Synthetic".into(),
                        platform: "Script".into(),
                        os: "test".into(),
                        version: "1".into(),
                    }),
                    track: Some(Track {
                        speed: 2.0,
                        course: 90.0,
                    }),
                }),
                ..Default::default()
            },
            4096,
        )
        .unwrap();
        let text = String::from_utf8(xml).unwrap();
        let doc = parse(&text).unwrap();
        assert_eq!(doc.root_element().attribute("uid"), Some("synthetic<&\""));
        let contacts: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("contact"))
            .collect();
        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].attribute("callsign"), Some("opaque"));
        for (name, key, value) in [
            ("__group", "name", "Blue"),
            ("precisionlocation", "altsrc", "GPS"),
            ("status", "battery", "75"),
            ("takv", "device", "Synthetic"),
            ("track", "course", "90"),
        ] {
            assert_eq!(
                doc.descendants()
                    .find(|n| n.has_tag_name(name))
                    .unwrap()
                    .attribute(key),
                Some(value)
            );
        }
    }

    #[test]
    fn controls_require_exact_path_and_version() {
        assert_eq!(request(b"<event type='t-x-takp-q'><detail><TakControl><TakRequest version='1'/></TakControl></detail></event>").unwrap(),Some(true));
        assert_eq!(request(b"<event type='t-x-takp-q'><detail><TakControl><TakRequest version='01'/></TakControl></detail></event>").unwrap(),Some(false));
        assert_eq!(request(b"<event type='t-x-takp-q'><detail><extension><TakControl><TakRequest version='1'/></TakControl></extension></detail></event>").unwrap(),Some(false));
        assert_eq!(request(b"<event><detail><TakControl><TakRequest version='1'/></TakControl></detail></event>").unwrap(),None);
    }

    #[test]
    fn control_only_binary_message_is_not_an_event() {
        let mut reader = Reader::new([0xbf, 2, 0x0a, 0].as_slice(), 4096);
        reader.use_protobuf();
        assert!(reader.next_event().unwrap().is_none());
    }
}
