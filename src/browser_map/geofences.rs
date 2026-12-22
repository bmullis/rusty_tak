//! Channel-scoped geofencing rules and breach acknowledgement endpoints
//! (`/map/api/geofences*`).
//!
//! Same-origin JSON CSRF enforcement (with `geofence_rule` / `geofence_ack`
//! `csrf_rejected` audit attribution) is enforced structurally by
//! [`super::gate::MapHttpGate`] on every mutating request.
use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, error_response, json_response},
};
use crate::https::Response;
use serde_json::{Value, json};
use std::{collections::BTreeSet, io};

struct GeofenceChannelContext {
    is_admin: bool,
    receive_channels: Vec<String>,
    send_channels: Vec<String>,
    send_set: BTreeSet<String>,
}

fn all_defined_channels(map: &BrowserMap) -> io::Result<Vec<String>> {
    let db = map.devices().connect(false)?;
    let mut stmt = db
        .prepare("SELECT name FROM channels ORDER BY name ASC")
        .map_err(io::Error::other)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(io::Error::other)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(io::Error::other)?);
    }
    Ok(out)
}

fn geofence_channel_context(map: &BrowserMap, actor: &str) -> Result<GeofenceChannelContext, u16> {
    let Ok(is_admin) = map.devices().is_admin(actor) else {
        return Err(503);
    };
    let Ok(viewer_grants) = map.devices().viewer_grants(actor) else {
        return Err(503);
    };
    let mut receive_channels: Vec<String> = viewer_grants
        .grants
        .into_iter()
        .filter_map(|(ch, (_, receive))| receive.then_some(ch))
        .collect();
    receive_channels.sort();
    let send_set: BTreeSet<String> = viewer_grants.send_channels.iter().cloned().collect();
    let send_channels = if is_admin {
        let Ok(all) = all_defined_channels(map) else {
            return Err(503);
        };
        all
    } else {
        viewer_grants.send_channels
    };
    Ok(GeofenceChannelContext {
        is_admin,
        receive_channels,
        send_channels,
        send_set,
    })
}

fn can_manage_geofence_channel(map: &BrowserMap, actor: &str, channel: &str) -> Result<bool, u16> {
    match map.devices().is_admin(actor) {
        Ok(true) => return Ok(true),
        Ok(false) => {}
        Err(_) => return Err(503),
    }
    match map.devices().channel_grant(actor, channel) {
        Ok((send, _)) => Ok(send),
        Err(_) => Err(503),
    }
}

pub(super) fn build_geofences_sse_snapshot(
    map: &BrowserMap,
    recipient: &str,
) -> Result<Option<Value>, u16> {
    let Some(store) = map.stores.geofences() else {
        return Ok(None);
    };
    let GeofenceChannelContext {
        is_admin,
        receive_channels,
        send_channels,
        send_set,
    } = geofence_channel_context(map, recipient)?;
    let rules = match store.list_rules_for_channels(&receive_channels) {
        Ok(rules) => rules,
        Err(_) => {
            crate::audit::record("geofence_store", "unavailable", None, None);
            return Err(503);
        }
    };
    let breaches = match store
        .list_breaches_for_channels(&receive_channels, crate::geofence::MAX_GEOFENCE_BREACHES)
    {
        Ok(breaches) => breaches,
        Err(_) => {
            crate::audit::record("geofence_store", "unavailable", None, None);
            return Err(503);
        }
    };
    let rules_json: Vec<Value> = rules
        .iter()
        .map(|r| r.json(is_admin || send_set.contains(&r.channel)))
        .collect();
    let breaches_json: Vec<Value> = breaches
        .iter()
        .map(|b| b.json(is_admin || send_set.contains(&b.channel)))
        .collect();
    Ok(Some(json!({
        "configured": true,
        "rules": rules_json,
        "breaches": breaches_json,
        "sendChannels": send_channels,
    })))
}

pub(super) fn handle(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let target = ctx.path();
    let method = ctx.method();
    if target == "/map/api/geofences" {
        return match method {
            "GET" => handle_get_geofences(map, ctx.actor()),
            "POST" => handle_create_geofence(map, ctx),
            _ => Response::empty(405),
        };
    }
    if target == "/map/api/geofences/breaches" {
        return if method == "GET" {
            handle_get_geofence_breaches(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if let Some(raw_id) = target
        .strip_prefix("/map/api/geofences/breaches/")
        .and_then(|rest| rest.strip_suffix("/acknowledge"))
        && !raw_id.is_empty()
        && !raw_id.contains('/')
    {
        return if method == "POST" {
            handle_acknowledge_breach(map, ctx, raw_id)
        } else {
            Response::empty(405)
        };
    }
    if let Some(raw_id) = target
        .strip_prefix("/map/api/geofences/")
        .and_then(|rest| rest.strip_suffix("/toggle"))
        && !raw_id.is_empty()
        && !raw_id.contains('/')
    {
        return if method == "POST" {
            handle_toggle_geofence(map, ctx, raw_id)
        } else {
            Response::empty(405)
        };
    }
    if let Some(raw_id) = target.strip_prefix("/map/api/geofences/")
        && !raw_id.is_empty()
        && !raw_id.contains('/')
    {
        return match method {
            "PUT" => handle_update_geofence(map, ctx, raw_id, false),
            "PATCH" => handle_update_geofence(map, ctx, raw_id, true),
            "DELETE" => handle_delete_geofence(map, ctx, raw_id),
            _ => Response::empty(405),
        };
    }
    error_response(404, "Not found.")
}

fn handle_get_geofences(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.geofences() else {
        return json_response(
            200,
            json!({
                "configured": false,
                "rules": [],
            }),
        );
    };
    let Ok(GeofenceChannelContext {
        is_admin,
        receive_channels,
        send_channels,
        send_set,
    }) = geofence_channel_context(map, actor)
    else {
        return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
    };
    match store.list_rules_for_channels(&receive_channels) {
        Ok(rules) => {
            let items: Vec<Value> = rules
                .iter()
                .map(|r| r.json(is_admin || send_set.contains(&r.channel)))
                .collect();
            json_response(
                200,
                json!({
                    "configured": true,
                    "rules": items,
                    "channels": receive_channels,
                    "sendChannels": send_channels,
                }),
            )
        }
        Err(_) => {
            crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            error_response(503, "Geofence store is temporarily unavailable.")
        }
    }
}

fn handle_create_geofence(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let Some(store) = map.stores.geofences() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Geofence store is not configured on this server.",
            }),
        );
    };
    let fields = match ctx.json_object(&[
        "name",
        "channel",
        "triggerMode",
        "affiliation",
        "vertices",
        "enabled",
        "broadcastCot",
    ]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let input = match parse_geofence_rule_input(&fields, None) {
        Ok(input) => input,
        Err(resp) => return resp,
    };
    match can_manage_geofence_channel(map, actor, &input.channel) {
        Ok(true) => {}
        Ok(false) => {
            crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
            return error_response(
                403,
                "Send access to the target channel or administrator role is required.",
            );
        }
        Err(status) => {
            crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
            return error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        }
    }
    match store.create_rule(&input) {
        Ok(rule) => {
            map.notify_change();
            crate::audit::record("geofence_rule", "created", Some(actor), Some(actor));
            json_response(201, rule.json(true))
        }
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            error_response(err.status(), err.message())
        }
    }
}

fn handle_toggle_geofence(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>, raw_id: &str) -> Response {
    let actor = ctx.actor();
    let Some(store) = map.stores.geofences() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Geofence store is not configured on this server.",
            }),
        );
    };
    let id = match parse_geofence_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let enabled = if ctx.body().is_empty() {
        None
    } else {
        let fields = match ctx.json_object(&["enabled"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        match fields.get("enabled") {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return error_response(400, "enabled must be a boolean."),
        }
    };
    let existing = match store.get_rule(id) {
        Ok(Some(rule)) => rule,
        Ok(None) => return error_response(404, "Unknown geofence rule."),
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            return error_response(err.status(), err.message());
        }
    };
    match can_manage_geofence_channel(map, actor, &existing.channel) {
        Ok(true) => {}
        Ok(false) => {
            crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
            return error_response(
                403,
                "Send access to the rule's channel or administrator role is required.",
            );
        }
        Err(status) => {
            crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
            return error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        }
    }
    match store.set_rule_enabled(id, enabled) {
        Ok(rule) => {
            map.notify_change();
            crate::audit::record("geofence_rule", "toggled", Some(actor), Some(actor));
            json_response(200, rule.json(true))
        }
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            error_response(err.status(), err.message())
        }
    }
}

fn handle_update_geofence(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_id: &str,
    partial: bool,
) -> Response {
    let actor = ctx.actor();
    let Some(store) = map.stores.geofences() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Geofence store is not configured on this server.",
            }),
        );
    };
    let id = match parse_geofence_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let fields = match ctx.json_object(&[
        "name",
        "channel",
        "triggerMode",
        "affiliation",
        "vertices",
        "enabled",
        "broadcastCot",
    ]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let existing = match store.get_rule(id) {
        Ok(Some(rule)) => rule,
        Ok(None) => return error_response(404, "Unknown geofence rule."),
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            return error_response(err.status(), err.message());
        }
    };
    match can_manage_geofence_channel(map, actor, &existing.channel) {
        Ok(true) => {}
        Ok(false) => {
            crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
            return error_response(
                403,
                "Send access to the rule's channel or administrator role is required.",
            );
        }
        Err(status) => {
            crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
            return error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        }
    }
    let input = match parse_geofence_rule_input(&fields, partial.then_some(&existing)) {
        Ok(input) => input,
        Err(resp) => return resp,
    };
    if input.channel != existing.channel {
        match can_manage_geofence_channel(map, actor, &input.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                return error_response(
                    403,
                    "Send access to the target channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                return error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
    }
    match store.update_rule(id, &input) {
        Ok(rule) => {
            map.notify_change();
            crate::audit::record("geofence_rule", "updated", Some(actor), Some(actor));
            json_response(200, rule.json(true))
        }
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            error_response(err.status(), err.message())
        }
    }
}

fn handle_delete_geofence(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>, raw_id: &str) -> Response {
    let actor = ctx.actor();
    let Some(store) = map.stores.geofences() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Geofence store is not configured on this server.",
            }),
        );
    };
    let id = match parse_geofence_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    let existing = match store.get_rule(id) {
        Ok(Some(rule)) => rule,
        Ok(None) => return error_response(404, "Unknown geofence rule."),
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            return error_response(err.status(), err.message());
        }
    };
    match can_manage_geofence_channel(map, actor, &existing.channel) {
        Ok(true) => {}
        Ok(false) => {
            crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
            return error_response(
                403,
                "Send access to the rule's channel or administrator role is required.",
            );
        }
        Err(status) => {
            crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
            return error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        }
    }
    match store.delete_rule(id) {
        Ok(true) => {
            map.notify_change();
            crate::audit::record("geofence_rule", "deleted", Some(actor), Some(actor));
            json_response(200, json!({ "id": id, "deleted": true }))
        }
        Ok(false) => error_response(404, "Unknown geofence rule."),
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            error_response(err.status(), err.message())
        }
    }
}

fn handle_get_geofence_breaches(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.geofences() else {
        return json_response(
            200,
            json!({
                "configured": false,
                "breaches": [],
            }),
        );
    };
    let Ok(GeofenceChannelContext {
        is_admin,
        receive_channels,
        send_set,
        ..
    }) = geofence_channel_context(map, actor)
    else {
        return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
    };
    match store
        .list_breaches_for_channels(&receive_channels, crate::geofence::MAX_GEOFENCE_BREACHES)
    {
        Ok(breaches) => {
            let items: Vec<Value> = breaches
                .iter()
                .map(|b| b.json(is_admin || send_set.contains(&b.channel)))
                .collect();
            json_response(
                200,
                json!({
                    "configured": true,
                    "breaches": items,
                }),
            )
        }
        Err(_) => {
            crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            error_response(503, "Geofence store is temporarily unavailable.")
        }
    }
}

fn handle_acknowledge_breach(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_id: &str,
) -> Response {
    let actor = ctx.actor();
    let Some(store) = map.stores.geofences() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "error": "Geofence store is not configured on this server.",
            }),
        );
    };
    let id = match parse_geofence_id(raw_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    let existing = match store.get_breach(id) {
        Ok(Some(breach)) => breach,
        Ok(None) => return error_response(404, "Unknown geofence breach."),
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            return error_response(err.status(), err.message());
        }
    };
    match can_manage_geofence_channel(map, actor, &existing.channel) {
        Ok(true) => {}
        Ok(false) => {
            crate::audit::record("geofence_ack", "forbidden", Some(actor), Some(actor));
            return error_response(
                403,
                "Send access to the breach's channel or administrator role is required.",
            );
        }
        Err(status) => {
            crate::audit::record("geofence_ack", "unavailable", Some(actor), Some(actor));
            return error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        }
    }
    match store.acknowledge_breach(id, actor) {
        Ok(breach) => {
            map.notify_change();
            crate::audit::record("geofence_ack", "acknowledged", Some(actor), Some(actor));
            json_response(200, breach.json(true))
        }
        Err(err) => {
            if err == crate::geofence::StoreError::Unavailable {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
            }
            error_response(err.status(), err.message())
        }
    }
}

fn parse_geofence_id(raw: &str) -> Result<i64, Response> {
    if raw.is_empty() || raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(error_response(400, "Invalid geofence ID."));
    }
    raw.parse::<i64>()
        .ok()
        .filter(|&id| id > 0)
        .ok_or_else(|| error_response(400, "Invalid geofence ID."))
}

fn parse_geofence_vertices(value: &Value) -> Result<Vec<[f64; 2]>, Response> {
    let Some(arr) = value.as_array() else {
        return Err(error_response(
            400,
            "vertices must be an array of [lat, lon] pairs.",
        ));
    };
    let mut raw = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(pair) = item.as_array() else {
            return Err(error_response(
                400,
                "Each vertex must be a [lat, lon] array of two numbers.",
            ));
        };
        if pair.len() != 2 {
            return Err(error_response(
                400,
                "Each vertex must be a [lat, lon] array of two numbers.",
            ));
        }
        let (Some(lat), Some(lon)) = (pair[0].as_f64(), pair[1].as_f64()) else {
            return Err(error_response(
                400,
                "Vertex coordinates must be finite numbers.",
            ));
        };
        raw.push([lat, lon]);
    }
    crate::geofence::validate_vertices(&raw).map_err(|msg| error_response(400, &msg))
}

fn parse_geofence_rule_input(
    fields: &serde_json::Map<String, Value>,
    existing: Option<&crate::geofence::Rule>,
) -> Result<crate::geofence::RuleInput, Response> {
    let name = match fields.get("name") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(error_response(400, "name must be a string."));
            };
            crate::geofence::validate_rule_name(s).map_err(|msg| error_response(400, &msg))?
        }
        None => match existing {
            Some(rule) => rule.name.clone(),
            None => return Err(error_response(400, "Provide a geofence name.")),
        },
    };
    let channel = match fields.get("channel") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(error_response(400, "channel must be a string."));
            };
            crate::channel::validate_name(s).map_err(|e| error_response(400, &e.to_string()))?;
            s.to_owned()
        }
        None => match existing {
            Some(rule) => rule.channel.clone(),
            None => return Err(error_response(400, "Choose a target channel.")),
        },
    };
    let trigger_mode = match fields.get("triggerMode") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(error_response(400, "triggerMode must be a string."));
            };
            crate::geofence::TriggerMode::parse(s).map_err(|msg| error_response(400, &msg))?
        }
        None => match existing {
            Some(rule) => rule.trigger_mode,
            None => {
                return Err(error_response(
                    400,
                    "triggerMode must be enter, exit, or both.",
                ));
            }
        },
    };
    let affiliation = match fields.get("affiliation") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(error_response(400, "affiliation must be a string."));
            };
            crate::geofence::AffiliationFilter::parse(s).map_err(|msg| error_response(400, &msg))?
        }
        None => existing.map_or(crate::geofence::AffiliationFilter::All, |r| r.affiliation),
    };
    let vertices = match fields.get("vertices") {
        Some(val) => parse_geofence_vertices(val)?,
        None => match existing {
            Some(rule) => rule.vertices.clone(),
            None => {
                return Err(error_response(400, "Provide at least 3 polygon vertices."));
            }
        },
    };
    let enabled = match fields.get("enabled") {
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(error_response(400, "enabled must be a boolean.")),
        None => existing.is_none_or(|r| r.enabled),
    };
    let broadcast_cot = match fields.get("broadcastCot") {
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(error_response(400, "broadcastCot must be a boolean."));
        }
        None => existing.is_some_and(|r| r.broadcast_cot),
    };
    Ok(crate::geofence::RuleInput {
        name,
        channel,
        trigger_mode,
        affiliation,
        vertices,
        enabled,
        broadcast_cot,
    })
}
