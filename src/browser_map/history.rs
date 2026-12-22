//! Authenticated, channel-scoped historical track export (`GET /map/api/history`).
use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, error_response, json_response},
};
use crate::https::Response;
use serde_json::json;

pub(super) fn handle(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let recipient = ctx.actor();
    let Some(history) = map.stores.history() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Track history is not configured on this server.",
            }),
        );
    };
    let params = match ctx.query_params(&["format", "channel", "uid", "since", "until", "limit"]) {
        Ok(params) => params,
        Err(resp) => return resp,
    };
    let format = match params.get("format").map(String::as_str) {
        None | Some("") => crate::history::ExportFormat::Json,
        Some(raw) => match crate::history::ExportFormat::parse(raw) {
            Ok(fmt) => fmt,
            Err(_) => {
                return error_response(400, "format must be json, geojson, or kml.");
            }
        },
    };
    let requested_channel = match params.get("channel").map(String::as_str) {
        None | Some("") => None,
        Some(ch) => {
            if let Err(err) = crate::channel::validate_name(ch) {
                return error_response(400, &err.to_string());
            }
            Some(ch.to_owned())
        }
    };
    let uid = match params.get("uid").map(String::as_str) {
        None | Some("") => None,
        Some(u) if u.len() <= 256 && !u.chars().any(char::is_control) => Some(u.to_owned()),
        Some(_) => return error_response(400, "Invalid uid parameter."),
    };
    let since_ms = match params.get("since").map(String::as_str) {
        None | Some("") => None,
        Some(raw) => match crate::history::parse_rfc3339_ms(raw) {
            Ok(ms) => Some(ms),
            Err(_) => {
                return error_response(400, "since must be a valid RFC 3339 timestamp.");
            }
        },
    };
    let until_ms = match params.get("until").map(String::as_str) {
        None | Some("") => None,
        Some(raw) => match crate::history::parse_rfc3339_ms(raw) {
            Ok(ms) => Some(ms),
            Err(_) => {
                return error_response(400, "until must be a valid RFC 3339 timestamp.");
            }
        },
    };
    if let (Some(since), Some(until)) = (since_ms, until_ms)
        && since > until
    {
        return error_response(400, "since must not be after until.");
    }
    let limit = match params.get("limit").map(String::as_str) {
        None | Some("") => crate::history::DEFAULT_EXPORT_LIMIT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=crate::history::MAX_EXPORT_LIMIT).contains(&n) => n,
            _ => {
                return error_response(400, "limit must be an integer between 1 and 5000.");
            }
        },
    };

    let Ok(receive_channels) = map.viewer_receive_channels(recipient) else {
        return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
    };

    let query_channels = if let Some(ch) = requested_channel {
        if !receive_channels.iter().any(|allowed| allowed == &ch) {
            crate::audit::record(
                "history_export",
                "forbidden",
                Some(recipient),
                Some(recipient),
            );
            return error_response(403, "You do not have receive access to that channel.");
        }
        vec![ch]
    } else {
        receive_channels
    };

    let result = match history.query(&crate::history::Query {
        channels: Some(query_channels),
        uid,
        since_ms,
        until_ms,
        limit,
    }) {
        Ok(result) => result,
        Err(_) => {
            crate::audit::record(
                "history_export",
                "unavailable",
                Some(recipient),
                Some(recipient),
            );
            return error_response(503, "Track history store is temporarily unavailable.");
        }
    };

    crate::audit::record(
        "history_export",
        "allowed",
        Some(recipient),
        Some(recipient),
    );
    let mut headers = Vec::new();
    if matches!(
        format,
        crate::history::ExportFormat::GeoJson | crate::history::ExportFormat::Kml
    ) {
        headers.push((
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", format.filename()),
        ));
    }
    Response {
        status: 200,
        content_type: format.content_type(),
        body: crate::history::render_export(&result, format),
        headers,
    }
}
