//! Authenticated Operator Admin Console API under `/map/api/admin/*`.
//!
//! Authentication, enabled-device admission, CLI-granted `admin_roles`
//! enforcement, and mutating-route same-origin JSON CSRF protection are all
//! enforced structurally by [`super::gate::MapHttpGate`] before any handler in
//! this module tree runs. Secrets and PEM material are never logged.
mod devices;
mod enrollment;
mod ops;
mod status_health;

use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, error_response},
};
use crate::https::Response;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;

const EXPIRY_SOON_24H_SECS: i64 = 86_400;
const EXPIRY_SOON_7D_SECS: i64 = 7 * 86_400;

pub(super) fn table_exists(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
}

pub(super) fn local_user_names(db: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut names = HashMap::new();
    if table_exists(db, "local_users")? {
        let mut stmt = db.prepare("SELECT device, name FROM local_users")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (device_id, name) = row?;
            names.insert(device_id, name);
        }
    }
    Ok(names)
}

pub(super) fn mode_name(send: bool, receive: bool) -> Option<&'static str> {
    match (send, receive) {
        (true, true) => Some("both"),
        (true, false) => Some("send"),
        (false, true) => Some("receive"),
        (false, false) => None,
    }
}

pub(crate) fn expiry_status(expires_at: Option<i64>, now: i64) -> &'static str {
    match expires_at {
        None => "unknown",
        Some(exp) if exp <= now => "expired",
        Some(exp) if exp <= now.saturating_add(EXPIRY_SOON_24H_SECS) => "within_24h",
        Some(exp) if exp <= now.saturating_add(EXPIRY_SOON_7D_SECS) => "within_7d",
        Some(_) => "ok",
    }
}

pub(super) fn video_feed_json(feed: crate::video::Feed) -> Value {
    json!({
        "uid": feed.uid,
        "alias": feed.alias,
        "protocol": feed.protocol,
        "url": feed.url,
        "host": feed.host,
        "port": feed.port,
        "path": feed.path,
        "active": feed.active,
        "channel": feed.channel,
        "createdAt": crate::shared_point::zulu(feed.created_at_ms),
        "updatedAt": crate::shared_point::zulu(feed.updated_at_ms),
    })
}

pub(super) fn handle(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    debug_assert!(
        ctx.is_admin(),
        "MapHttpGate must verify admin role before admin::handle"
    );
    let target = ctx.path();
    let method = ctx.method();

    if target == "/map/api/admin/status" {
        return if method == "GET" {
            status_health::admin_status(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/health" {
        return if method == "GET" {
            status_health::admin_health(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/sessions" {
        return if method == "GET" {
            status_health::admin_list_sessions(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if let Some(raw_id) = target
        .strip_prefix("/map/api/admin/sessions/")
        .and_then(|rest| rest.strip_suffix("/disconnect"))
        && !raw_id.is_empty()
        && !raw_id.contains('/')
    {
        return if method == "POST" {
            status_health::admin_disconnect_session(map, ctx, raw_id)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/devices" {
        return match method {
            "GET" => devices::admin_list_devices(map, ctx.actor()),
            "POST" => devices::admin_create_device(map, ctx),
            _ => Response::empty(405),
        };
    }
    if target == "/map/api/admin/devices/bulk-grants" {
        return if method == "POST" {
            devices::admin_bulk_device_grants(map, ctx)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/devices/bulk-status" {
        return if method == "POST" {
            devices::admin_bulk_device_status(map, ctx)
        } else {
            Response::empty(405)
        };
    }
    if let Some(id) = target
        .strip_prefix("/map/api/admin/devices/")
        .and_then(|rest| rest.strip_suffix("/status"))
        && !id.contains('/')
    {
        return if method == "POST" {
            devices::admin_set_device_status(map, ctx, id)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/channels" {
        return match method {
            "GET" => devices::admin_list_channels(map, ctx.actor()),
            "POST" => devices::admin_create_channel(map, ctx),
            _ => Response::empty(405),
        };
    }
    if let Some(name) = target
        .strip_prefix("/map/api/admin/channels/")
        .and_then(|rest| rest.strip_suffix("/grants"))
        && !name.contains('/')
    {
        return if method == "PUT" {
            devices::admin_set_channel_grant(map, ctx, name)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/enrollment-templates" {
        return match method {
            "GET" => enrollment::admin_list_enrollment_templates(map, ctx.actor()),
            "POST" => enrollment::admin_create_enrollment_template(map, ctx),
            _ => Response::empty(405),
        };
    }
    if let Some(raw_name) = target.strip_prefix("/map/api/admin/enrollment-templates/")
        && !raw_name.is_empty()
        && !raw_name.contains('/')
    {
        return if method == "DELETE" {
            enrollment::admin_delete_enrollment_template(map, ctx, raw_name)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/enrollments" {
        return match method {
            "GET" => enrollment::admin_list_enrollments(map, ctx.actor()),
            "POST" => enrollment::admin_create_enrollment(map, ctx),
            _ => Response::empty(405),
        };
    }
    if target == "/map/api/admin/enrollments/batch" {
        return if method == "POST" {
            enrollment::admin_create_enrollment_batch(map, ctx)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/enrollments/package" {
        return if method == "POST" {
            enrollment::admin_generate_onboarding_package(map, ctx)
        } else {
            Response::empty(405)
        };
    }
    if let Some(name) = target
        .strip_prefix("/map/api/admin/enrollments/")
        .and_then(|rest| rest.strip_suffix("/disable"))
        && !name.contains('/')
    {
        return if method == "POST" {
            enrollment::admin_disable_enrollment(map, ctx, name)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/missions" {
        return if method == "GET" {
            ops::admin_list_missions(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if let Some(name) = target
        .strip_prefix("/map/api/admin/missions/")
        .and_then(|rest| rest.strip_suffix("/channel"))
        && !name.contains('/')
    {
        return if method == "PUT" {
            ops::admin_set_mission_channel(map, ctx, name)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/packages" {
        return if method == "GET" {
            ops::admin_list_packages(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/profiles" {
        return if method == "GET" {
            ops::admin_list_profiles(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/plugins" {
        return if method == "GET" {
            ops::admin_list_plugins(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/videos" {
        return match method {
            "GET" => ops::admin_list_videos(map, ctx.actor()),
            "POST" => ops::admin_upsert_video(map, ctx),
            _ => Response::empty(405),
        };
    }
    if let Some(raw_uid) = target
        .strip_prefix("/map/api/admin/videos/")
        .and_then(|rest| rest.strip_suffix("/active"))
        && !raw_uid.contains('/')
    {
        return if method == "POST" {
            ops::admin_set_video_active(map, ctx, raw_uid)
        } else {
            Response::empty(405)
        };
    }
    if let Some(raw_uid) = target.strip_prefix("/map/api/admin/videos/")
        && !raw_uid.is_empty()
        && !raw_uid.contains('/')
    {
        return if method == "DELETE" {
            ops::admin_delete_video(map, ctx, raw_uid)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/history" {
        return if method == "GET" {
            ops::admin_history(map, ctx.actor())
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/history/prune" {
        return if method == "POST" {
            ops::admin_prune_history(map, ctx)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/audit" {
        return if method == "GET" {
            ops::admin_list_audit(ctx)
        } else {
            Response::empty(405)
        };
    }
    if target == "/map/api/admin/audit/export" {
        return if method == "GET" {
            ops::admin_export_audit(ctx)
        } else {
            Response::empty(405)
        };
    }
    error_response(404, "Not found.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_status_classifies_all_tiers() {
        let now = 1_700_000_000;
        assert_eq!(expiry_status(None, now), "unknown");
        assert_eq!(expiry_status(Some(now - 1), now), "expired");
        assert_eq!(expiry_status(Some(now), now), "expired");
        assert_eq!(expiry_status(Some(now + 3600), now), "within_24h");
        assert_eq!(expiry_status(Some(now + 86_400), now), "within_24h");
        assert_eq!(expiry_status(Some(now + 86_401), now), "within_7d");
        assert_eq!(expiry_status(Some(now + 7 * 86_400), now), "within_7d");
        assert_eq!(expiry_status(Some(now + 7 * 86_400 + 1), now), "ok");
    }
}
