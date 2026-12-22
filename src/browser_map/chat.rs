//! Channel-scoped GeoChat (`b-t-f`) ring buffer and `/map/api/chat` endpoints.
//!
//! Same-origin JSON CSRF enforcement for `POST /map/api/chat` is handled
//! structurally by [`super::gate::MapHttpGate`].
use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, error_response, json_response},
};
use crate::https::Response;
use roxmltree::Document;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    sync::{Arc, Mutex},
};

const MAX_CHAT_MESSAGES: usize = 200;
const MAX_CHAT_MESSAGE_CHARS: usize = 500;
const MAX_CHAT_CALLSIGN_CHARS: usize = 64;
const CHAT_STALE_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug)]
struct ChatRecord {
    id: String,
    channels: BTreeSet<String>,
    callsign: String,
    message: String,
    sent_at_ms: i64,
    source: &'static str,
}

struct InboundChat {
    id: String,
    callsign: String,
    message: String,
}

pub(super) struct ChatBuffer {
    records: Mutex<VecDeque<ChatRecord>>,
}

impl Default for ChatBuffer {
    fn default() -> Self {
        Self {
            records: Mutex::new(VecDeque::with_capacity(MAX_CHAT_MESSAGES)),
        }
    }
}

impl ChatBuffer {
    fn push(&self, record: ChatRecord) {
        let mut chat = self.records.lock().unwrap_or_else(|e| e.into_inner());
        if chat.len() >= MAX_CHAT_MESSAGES {
            chat.pop_front();
        }
        chat.push_back(record);
    }

    fn snapshot(&self) -> Vec<ChatRecord> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Observe an inbound CoT event. Returns `Ok((matched, changed))`.
    pub(super) fn observe(
        &self,
        devices: &crate::device::Store,
        sender: &str,
        event: &[u8],
    ) -> io::Result<(bool, bool)> {
        let Some(inbound) = parse_inbound_chat(event, sender) else {
            return Ok((false, false));
        };
        let channels = devices.publication_channels(sender)?;
        if channels.is_empty() {
            return Ok((true, false));
        }
        self.push(ChatRecord {
            id: inbound.id,
            channels,
            callsign: inbound.callsign,
            message: inbound.message,
            sent_at_ms: crate::shared_point::now_ms(),
            source: "cot",
        });
        Ok((true, true))
    }
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => {}
            other => out.push(other),
        }
    }
    out
}

fn random_uuid_v4() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| io::Error::other("random generation failed"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}

/// Build an ATAK-compatible GeoChat (`b-t-f`) CoT XML event strictly scoped to `channel`.
fn build_geochat_cot(
    sender_id: &str,
    channel: &str,
    callsign: &str,
    message: &str,
    msg_id: &str,
    now_ms: i64,
) -> Vec<u8> {
    let short_sender = &sender_id[..sender_id.len().min(12)];
    let sender_uid = format!("rt-toc-{short_sender}");
    let now_z = crate::shared_point::zulu(now_ms);
    let stale_z = crate::shared_point::zulu(now_ms.saturating_add(CHAT_STALE_MS));
    let channel_xml = escape_xml(channel);
    let callsign_xml = escape_xml(callsign);
    let message_xml = escape_xml(message);
    let msg_id_xml = escape_xml(msg_id);
    let uid_xml = escape_xml(&format!("GeoChat.{sender_uid}.{channel}.{msg_id}"));
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="b-t-f" time="{now}" start="{now}" stale="{stale}" how="h-g-i-g-o">"#,
            r#"<point lat="0.0" lon="0.0" hae="9999999.0" ce="9999999.0" le="9999999.0"/>"#,
            r#"<detail>"#,
            r#"<__chat parent="RootContactGroup" groupOwner="false" messageId="{msg_id}" chatroom="{channel}" id="{channel}" senderCallsign="{callsign}">"#,
            r#"<chatgrp uid0="{sender_uid}" uid1="{channel}" id="{channel}"/>"#,
            r#"</__chat>"#,
            r#"<link uid="{sender_uid}" type="a-f-G-U-C" relation="p-p"/>"#,
            r#"<remarks source="BAO.F.ATAK.{sender_uid}" to="{channel}" time="{now}">{message}</remarks>"#,
            r#"</detail></event>"#,
        ),
        uid = uid_xml,
        now = now_z,
        stale = stale_z,
        msg_id = msg_id_xml,
        channel = channel_xml,
        callsign = callsign_xml,
        sender_uid = sender_uid,
        message = message_xml,
    )
    .into_bytes()
}

fn parse_inbound_chat(event: &[u8], sender: &str) -> Option<InboundChat> {
    let document = Document::parse(std::str::from_utf8(event).ok()?).ok()?;
    let root = document.root_element();
    if !root.has_tag_name("event") {
        return None;
    }
    let raw_type = root.attribute("type")?.trim();
    // Accept standard GeoChat messages only; ignore delivery/read receipts (b-t-f-d-*).
    if raw_type != "b-t-f" {
        return None;
    }
    let detail = root.children().find(|n| n.has_tag_name("detail"))?;
    let remarks = detail.children().find(|n| n.has_tag_name("remarks"))?;
    let raw_message = remarks.text().unwrap_or("").trim();
    if raw_message.is_empty() {
        return None;
    }
    let message: String = raw_message
        .chars()
        .filter(|&c| {
            (!c.is_control() || matches!(c, '\t' | '\n')) && !matches!(c, '\u{FFFE}' | '\u{FFFF}')
        })
        .take(MAX_CHAT_MESSAGE_CHARS)
        .collect();
    let message = message.trim().to_owned();
    if message.is_empty() {
        return None;
    }
    let chat_el = detail.children().find(|n| n.has_tag_name("__chat"));
    let contact_el = detail.children().find(|n| n.has_tag_name("contact"));
    let raw_callsign = chat_el
        .and_then(|c| c.attribute("senderCallsign"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            contact_el
                .and_then(|c| c.attribute("callsign"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let default_callsign = format!("TAK-{}", &sender[..sender.len().min(8)]);
    let callsign: String = raw_callsign
        .unwrap_or(&default_callsign)
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .take(MAX_CHAT_CALLSIGN_CHARS)
        .collect();
    let callsign = if callsign.trim().is_empty() {
        default_callsign
    } else {
        callsign.trim().to_owned()
    };
    let raw_id = chat_el
        .and_then(|c| c.attribute("messageId"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .or_else(|| {
            root.attribute("uid")
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        });
    let id = match raw_id {
        Some(id) => id.to_owned(),
        None => random_uuid_v4().ok()?,
    };
    Some(InboundChat {
        id,
        callsign,
        message,
    })
}

pub(super) fn build_chat_snapshot(map: &BrowserMap, recipient: &str) -> Result<Value, u16> {
    let Ok(viewer_grants) = map.devices().viewer_grants(recipient) else {
        return Err(503);
    };
    let receive_set: BTreeSet<String> = viewer_grants
        .grants
        .into_iter()
        .filter_map(|(ch, (_, receive))| receive.then_some(ch))
        .collect();
    let receive_channels: Vec<String> = receive_set.iter().cloned().collect();
    let send_channels = viewer_grants.send_channels;

    let snapshot = map.chat.snapshot();
    let messages: Vec<Value> = snapshot
        .iter()
        .filter_map(|rec| {
            let visible_channels: Vec<&str> = rec
                .channels
                .intersection(&receive_set)
                .map(String::as_str)
                .collect();
            if visible_channels.is_empty() {
                return None;
            }
            Some(json!({
                "id": rec.id,
                "channel": visible_channels[0],
                "channels": visible_channels,
                "callsign": rec.callsign,
                "message": rec.message,
                "sentAt": rec.sent_at_ms as f64 / 1e3,
                "source": rec.source,
            }))
        })
        .collect();

    Ok(json!({
        "messages": messages,
        "channels": receive_channels,
        "sendChannels": send_channels,
        "maxMessageLength": MAX_CHAT_MESSAGE_CHARS,
    }))
}

pub(super) fn handle(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    if ctx.method() == "POST" {
        handle_post(map, ctx)
    } else {
        handle_get(map, ctx)
    }
}

/// Authenticated, channel-scoped GeoChat listing (`GET /map/api/chat`).
fn handle_get(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    match build_chat_snapshot(map, ctx.actor()) {
        Ok(body) => json_response(200, body),
        Err(status) => error_response(
            status,
            "Rusty TAK authorization is temporarily unavailable.",
        ),
    }
}

/// Authenticated, same-origin channel-scoped TOC GeoChat broadcast (`POST /map/api/chat`).
fn handle_post(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let sender = ctx.actor();
    let fields = match ctx.json_object(&["channel", "message", "callsign"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(channel) = fields.get("channel").and_then(Value::as_str) else {
        return error_response(400, "Choose a target channel.");
    };
    if let Err(err) = crate::channel::validate_name(channel) {
        return error_response(400, &err.to_string());
    }
    let Some(raw_message) = fields.get("message").and_then(Value::as_str) else {
        return error_response(400, "Provide a message string.");
    };
    let message = raw_message.trim();
    let message_chars = message.chars().count();
    if message.is_empty()
        || message_chars > MAX_CHAT_MESSAGE_CHARS
        || message.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n')) || matches!(c, '\u{FFFE}' | '\u{FFFF}')
        })
    {
        return error_response(
            400,
            "Message must be 1 to 500 characters without control characters.",
        );
    }
    let callsign = match fields.get("callsign") {
        None | Some(Value::Null) => match map.devices().local_user_name(sender) {
            Ok(Some(name)) => name,
            Ok(None) => format!("TOC-{}", &sender[..sender.len().min(8)]),
            Err(_) => {
                crate::audit::record("browser_chat", "unavailable", Some(sender), None);
                return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
            }
        },
        Some(value) => {
            let Some(raw_cs) = value.as_str() else {
                return error_response(400, "callsign must be a string.");
            };
            let trimmed = raw_cs.trim();
            let cs_chars = trimmed.chars().count();
            if trimmed.is_empty()
                || cs_chars > MAX_CHAT_CALLSIGN_CHARS
                || trimmed
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
            {
                return error_response(
                    400,
                    "Callsign must be 1 to 64 characters without control characters.",
                );
            }
            trimmed.to_owned()
        }
    };

    let send_allowed = match map.devices().channel_grant(sender, channel) {
        Ok((send, _)) => send,
        Err(_) => {
            crate::audit::record("browser_chat", "unavailable", Some(sender), None);
            return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
        }
    };
    if !send_allowed {
        crate::audit::record("browser_chat", "send_denied", Some(sender), None);
        return error_response(403, "You do not have send access to that channel.");
    }

    let Ok(msg_id) = random_uuid_v4() else {
        return error_response(503, "Unable to generate GeoChat message ID.");
    };
    let now_ms = crate::shared_point::now_ms();
    let cot_xml = build_geochat_cot(sender, channel, &callsign, message, &msg_id, now_ms);
    map.chat.push(ChatRecord {
        id: msg_id.clone(),
        channels: BTreeSet::from([channel.to_owned()]),
        callsign: callsign.clone(),
        message: message.to_owned(),
        sent_at_ms: now_ms,
        source: "browser",
    });
    map.broadcaster
        .publish_channel(map.devices(), channel, Arc::new(cot_xml));
    map.notify_change();
    crate::audit::record("browser_chat", "sent", Some(sender), None);

    json_response(
        201,
        json!({
            "id": msg_id,
            "channel": channel,
            "channels": [channel],
            "callsign": callsign,
            "message": message,
            "sentAt": now_ms as f64 / 1e3,
            "source": "browser",
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geochat_cot_escapes_xml_and_converts_to_tak_v1_protobuf() {
        let now_ms = crate::shared_point::now_ms();
        let xml = build_geochat_cot(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "ops",
            "TOC <1> & \"HQ\"",
            "Hold at CP <Alpha> & 'Bravo' > \"North\"",
            "11111111-2222-4333-8444-555555555555",
            now_ms,
        );
        let text = std::str::from_utf8(&xml).expect("valid UTF-8");
        let doc = Document::parse(text).expect("valid XML");
        let root = doc.root_element();
        assert_eq!(root.attribute("type"), Some("b-t-f"));
        let detail = root.children().find(|n| n.has_tag_name("detail")).unwrap();
        let chat = detail
            .children()
            .find(|n| n.has_tag_name("__chat"))
            .unwrap();
        assert_eq!(chat.attribute("chatroom"), Some("ops"));
        assert_eq!(chat.attribute("id"), Some("ops"));
        assert_eq!(chat.attribute("senderCallsign"), Some("TOC <1> & \"HQ\""));
        let remarks = detail
            .children()
            .find(|n| n.has_tag_name("remarks"))
            .unwrap();
        assert_eq!(remarks.attribute("to"), Some("ops"));
        assert_eq!(
            remarks.text(),
            Some("Hold at CP <Alpha> & 'Bravo' > \"North\"")
        );

        // Verify TAK Protocol v1 protobuf conversion succeeds cleanly
        let proto = crate::encoding::to_protobuf(&xml, crate::MAX_EVENT_BYTES)
            .expect("GeoChat XML converts cleanly to TAK v1 protobuf");
        assert!(!proto.is_empty());

        // Verify inbound parser extracts message & ignores delivery receipts (b-t-f-d-d)
        let parsed = parse_inbound_chat(&xml, "abcdef0123456789").expect("parses b-t-f");
        assert_eq!(parsed.callsign, "TOC <1> & \"HQ\"");
        assert_eq!(parsed.message, "Hold at CP <Alpha> & 'Bravo' > \"North\"");

        let receipt = text.replace(r#"type="b-t-f""#, r#"type="b-t-f-d-d""#);
        assert!(parse_inbound_chat(receipt.as_bytes(), "abcdef0123456789").is_none());
    }
}
