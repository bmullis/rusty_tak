//! Admin overview status, health telemetry, and live CoT session endpoints.
use super::{expiry_status, local_user_names, mode_name, table_exists};
use crate::{
    browser_map::{
        BrowserMap,
        gate::{AuthenticatedCtx, error_response, json_response, percent_decode},
    },
    https::Response,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::OffsetDateTime;

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub(super) fn admin_status(map: &BrowserMap, actor: &str) -> Response {
    let Ok(mut db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let status_summary = (|| -> rusqlite::Result<(Value, Value)> {
        let tx = db.transaction()?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let total_devices: i64 = tx.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))?;
        let enabled_devices: i64 =
            tx.query_row("SELECT COUNT(*) FROM devices WHERE enabled = 1", [], |r| {
                r.get(0)
            })?;
        let admin_count: i64 = if table_exists(&tx, "admin_roles")? {
            tx.query_row(
                "SELECT COUNT(*) FROM admin_roles a JOIN devices d ON d.id = a.device WHERE d.enabled = 1",
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        let (mut dev_expired, mut dev_24h, mut dev_7d, mut dev_ok, mut dev_unknown) =
            (0i64, 0i64, 0i64, 0i64, 0i64);
        if table_exists(&tx, "device_certificates")? {
            let mut stmt = tx.prepare(
                "SELECT c.not_after FROM devices d LEFT JOIN device_certificates c ON c.device = d.id WHERE d.enabled = 1",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, Option<i64>>(0))? {
                match expiry_status(row?, now) {
                    "expired" => dev_expired += 1,
                    "within_24h" => dev_24h += 1,
                    "within_7d" => dev_7d += 1,
                    "ok" => dev_ok += 1,
                    _ => dev_unknown += 1,
                }
            }
        } else {
            dev_unknown = enabled_devices;
        }
        let total_channels: i64 =
            tx.query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))?;
        let total_memberships: i64 =
            tx.query_row("SELECT COUNT(*) FROM memberships", [], |r| r.get(0))?;
        let (mut enr_expired, mut enr_24h, mut enr_7d, mut enr_ok) = (0i64, 0i64, 0i64, 0i64);
        let (total_enrollments, active_enrollments, disabled_enrollments, expired_enrollments) =
            if table_exists(&tx, "enrollment_scopes")? {
                let total: i64 =
                    tx.query_row("SELECT COUNT(*) FROM enrollment_scopes", [], |r| r.get(0))?;
                let active: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 1 AND expires > ?1",
                    [now],
                    |r| r.get(0),
                )?;
                let disabled: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 0",
                    [],
                    |r| r.get(0),
                )?;
                let expired: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 1 AND expires <= ?1",
                    [now],
                    |r| r.get(0),
                )?;
                let mut stmt =
                    tx.prepare("SELECT expires FROM enrollment_scopes WHERE enabled = 1")?;
                for row in stmt.query_map([], |r| r.get::<_, i64>(0))? {
                    match expiry_status(Some(row?), now) {
                        "expired" => enr_expired += 1,
                        "within_24h" => enr_24h += 1,
                        "within_7d" => enr_7d += 1,
                        _ => enr_ok += 1,
                    }
                }
                (total, active, disabled, expired)
            } else {
                (0, 0, 0, 0)
            };
        let counts = json!({
            "devices": {
                "total": total_devices,
                "enabled": enabled_devices,
                "disabled": total_devices - enabled_devices,
                "admins": admin_count,
            },
            "channels": {
                "total": total_channels,
                "memberships": total_memberships,
            },
            "enrollments": {
                "total": total_enrollments,
                "active": active_enrollments,
                "disabled": disabled_enrollments,
                "expired": expired_enrollments,
            }
        });
        let expiry_radar = json!({
            "devices": {
                "expired": dev_expired,
                "within24h": dev_24h,
                "within7d": dev_7d,
                "ok": dev_ok,
                "unknown": dev_unknown,
            },
            "enrollments": {
                "expired": enr_expired,
                "within24h": enr_24h,
                "within7d": enr_7d,
                "ok": enr_ok,
            }
        });
        Ok((counts, expiry_radar))
    })();
    let Ok((mut counts, expiry_radar)) = status_summary else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    match map.stores.status_counts() {
        Ok(optional_counts) => optional_counts.insert_into(&mut counts),
        Err(err) => {
            if let Some(event) = err.audit_event {
                crate::audit::record(event, "unavailable", None, Some(actor));
            }
            return error_response(503, err.message);
        }
    }
    let snap = map.monitor.snapshot();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(
        200,
        json!({
            "ready": snap.ready,
            "connectionLimit": snap.connection_limit,
            "connections": snap.connections,
            "sessions": snap.sessions,
            "accepted": snap.accepted,
            "closed": snap.closed,
            "capacityRejected": snap.capacity_rejected,
            "authenticationRejected": snap.authentication_rejected,
            "authorizationRejected": snap.authorization_rejected,
            "deliveries": snap.deliveries,
            "delivered": snap.delivered,
            "dropped": snap.dropped,
            "pending": snap.pending,
            "actor": actor,
            "onboardingPackageConfigured": map.ca_pem.is_some(),
            "expiryRadar": expiry_radar,
            "counts": counts,
        }),
    )
}

pub(super) fn admin_health(map: &BrowserMap, actor: &str) -> Response {
    let stores_health = match map.stores.health_summary() {
        Ok(summary) => summary.json(),
        Err(err) => {
            if let Some(event) = err.audit_event {
                crate::audit::record(event, "unavailable", None, Some(actor));
            }
            return error_response(503, err.message);
        }
    };

    let fed_snap = map
        .federation_telemetry
        .as_ref()
        .map(crate::federation::Telemetry::snapshot)
        .unwrap_or_default();
    let fed_link_state = if !fed_snap.configured {
        "unconfigured"
    } else if fed_snap.connected {
        "connected"
    } else {
        "disconnected"
    };
    let federation_health = json!({
        "configured": fed_snap.configured,
        "transport": fed_snap.transport,
        "bindAddr": fed_snap.bind_addr,
        "connectAddr": fed_snap.connect_addr,
        "peerIdentity": fed_snap.peer_identity,
        "channel": fed_snap.channel,
        "hostname": fed_snap.hostname,
        "connected": fed_snap.connected,
        "linkState": fed_link_state,
        "lastActivityAt": fed_snap.last_activity_at_ms.map(crate::shared_point::zulu),
    });

    let udp_snap = map
        .udp_ingest_telemetry
        .as_ref()
        .map(crate::udp_ingest::Telemetry::snapshot)
        .unwrap_or_default();
    let udp_health = json!({
        "configured": udp_snap.configured,
        "bindAddr": udp_snap.bind_addr,
        "identity": udp_snap.identity,
        "acceptedCount": udp_snap.accepted_count,
        "deniedCount": udp_snap.denied_count,
        "malformedCount": udp_snap.malformed_count,
        "lastAcceptedAt": udp_snap.last_accepted_at_ms.map(crate::shared_point::zulu),
    });

    let snap = map.monitor.snapshot();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(
        200,
        json!({
            "ready": snap.ready,
            "federation": federation_health,
            "udpIngest": udp_health,
            "stores": stores_health,
        }),
    )
}

pub(super) fn admin_list_sessions(map: &BrowserMap, actor: &str) -> Response {
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    struct SessionDeviceMeta {
        names: HashMap<String, String>,
        channels: HashMap<String, Vec<String>>,
        grants: HashMap<String, Vec<Value>>,
    }
    let meta = (|| -> rusqlite::Result<SessionDeviceMeta> {
        let names = local_user_names(&db)?;
        let mut channels = HashMap::<String, Vec<String>>::new();
        let mut grants = HashMap::<String, Vec<Value>>::new();
        let mut stmt =
            db.prepare("SELECT device, channel, send, receive FROM memberships ORDER BY channel")?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })? {
            let (device_id, ch, send, receive) = row?;
            if let Some(mode) = mode_name(send, receive) {
                channels
                    .entry(device_id.clone())
                    .or_default()
                    .push(ch.clone());
                grants.entry(device_id).or_default().push(json!({
                    "channel": ch,
                    "mode": mode,
                }));
            }
        }
        Ok(SessionDeviceMeta {
            names,
            channels,
            grants,
        })
    })();
    let Ok(meta) = meta else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let active = map.sessions.list();
    let sessions: Vec<Value> = active
        .into_iter()
        .map(|s| {
            let device_name = meta.names.get(&s.device_id).cloned();
            let channels = meta.channels.get(&s.device_id).cloned().unwrap_or_default();
            let grants = meta.grants.get(&s.device_id).cloned().unwrap_or_default();
            let is_self = s.device_id == actor;
            json!({
                "sessionId": s.session_id,
                "deviceId": s.device_id,
                "deviceName": device_name,
                "callsign": s.callsign,
                "encoding": s.encoding,
                "connectedAt": crate::shared_point::zulu(s.connected_at_ms),
                "lastActivityAt": s.last_activity_at_ms.map(crate::shared_point::zulu),
                "channels": channels,
                "grants": grants,
                "isSelf": is_self,
            })
        })
        .collect();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(200, json!({ "actor": actor, "sessions": sessions }))
}

pub(super) fn admin_disconnect_session(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_id: &str,
) -> Response {
    let actor = ctx.actor();
    let session_id = match percent_decode(raw_id, false) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if !valid_session_id(&session_id) {
        return error_response(400, "Invalid session identifier.");
    }
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    match map.sessions.disconnect(&session_id) {
        Some(info) => {
            crate::audit::record(
                "session_disconnect",
                "disconnected",
                Some(&info.device_id),
                Some(actor),
            );
            json_response(
                200,
                json!({
                    "sessionId": info.session_id,
                    "deviceId": info.device_id,
                    "disconnected": true,
                }),
            )
        }
        None => {
            crate::audit::record("session_disconnect", "not_found", None, Some(actor));
            error_response(404, "Unknown or inactive session.")
        }
    }
}
