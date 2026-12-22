//! Shared map points and shared objects write endpoints (`/map/api/points*`, `/map/api/objects*`).
//!
//! Same-origin `Origin` and `Content-Type: application/json` CSRF checks are
//! enforced structurally by [`super::gate::MapHttpGate`] before this handler runs.
use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, json_response},
};
use crate::https::Response;
use serde_json::{Value, json};

pub(super) fn is_write_path(target: &str) -> bool {
    ["/map/api/points", "/map/api/objects"].iter().any(|path| {
        target == *path
            || target
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('/') && rest.ends_with("/withdraw"))
    })
}

pub(super) fn handle_write(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let target = ctx.path();
    let creator = ctx.actor();
    let object = target.starts_with("/map/api/objects");
    let refused = |refusal: crate::shared_point::Refusal| {
        let message = match refusal {
            crate::shared_point::Refusal::NotFound if object => "No such shared map item.",
            crate::shared_point::Refusal::Unavailable if object => {
                "Shared map items are temporarily unavailable."
            }
            _ => refusal.message(),
        };
        json_response(refusal.status(), json!({ "error": message }))
    };
    let points = map.stores.points().expect("shared map routes need a store");
    let path = if object {
        "/map/api/objects"
    } else {
        "/map/api/points"
    };
    if target == path {
        let Ok(value) = serde_json::from_slice::<Value>(ctx.body()) else {
            return refused(crate::shared_point::Refusal::Invalid("Send a JSON object."));
        };
        let created = if object {
            points.create_object(creator, &value)
        } else {
            points.create(creator, &value)
        };
        return match created {
            Ok(point) => {
                map.notify_change();
                json_response(
                    201,
                    json!({ "uid": point.uid, "expiresAt": point.expires_ms as f64 / 1e3 }),
                )
            }
            Err(refusal) => refused(refusal),
        };
    }
    let uid = target
        .strip_prefix(path)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.strip_suffix("/withdraw"))
        .unwrap_or_default();
    let withdrawn = if object {
        points.withdraw_object(uid, creator)
    } else {
        points.withdraw(uid, creator)
    };
    match withdrawn {
        Ok(point) => {
            map.notify_change();
            json_response(
                200,
                json!({ "uid": point.uid, "withdrawnAt": point.withdrawn_ms.map(|ms| ms as f64 / 1e3) }),
            )
        }
        Err(refusal) => refused(refusal),
    }
}
