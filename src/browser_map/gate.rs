//! Structural HTTP security gate for `/map/*` and `/map/api/*` routes.
//!
//! Concentrates method checks, mTLS peer admission, optional admin-role
//! verification, automatic same-origin JSON CSRF protection for every mutating
//! request (`POST`, `PUT`, `PATCH`, `DELETE`), strict JSON/query decoding, and
//! response security headers (`Content-Security-Policy`, `Cache-Control: no-store`
//! while preserving `.mbtiles` tile cache policies, `X-Content-Type-Options`,
//! and `Referrer-Policy`) behind one seam so domain handlers cannot accidentally
//! bypass security invariants.
use crate::{
    device::{Store, identity},
    https::{Request, Response},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io};

/// Audit event emitted when authentication or device admission fails at the gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessAudit {
    None,
    OperatorAccess,
    SseStream,
}

/// Audit event emitted when a mutating request fails automatic CSRF validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsrfAudit {
    None,
    OperatorRequest,
    GeofenceRule,
    GeofenceAck,
}

/// Declarative security policy enforced by [`MapHttpGate`] before a handler runs.
#[derive(Clone, Copy, Debug)]
pub struct RoutePolicy {
    pub allowed_methods: &'static [&'static str],
    pub require_admin: bool,
    pub html_error_body: bool,
    pub access_audit: AccessAudit,
    pub csrf_audit: CsrfAudit,
}

/// Authenticated, admitted, and (for mutating methods) CSRF-verified request context.
///
/// Domain handlers accept `&AuthenticatedCtx` rather than raw [`Request`] values so
/// authentication, admin gating, and CSRF checks are enforced structurally at the seam.
pub struct AuthenticatedCtx<'a> {
    actor: String,
    is_admin: bool,
    method: &'a str,
    path: &'a str,
    query: &'a str,
    body: &'a [u8],
}

impl<'a> AuthenticatedCtx<'a> {
    /// Verified 64-hex SHA-256 device identity of the authenticated mTLS peer.
    pub fn actor(&self) -> &str {
        &self.actor
    }

    /// True when the gate verified an enabled `admin_roles` entry for `actor`.
    pub fn is_admin(&self) -> bool {
        self.is_admin
    }

    /// HTTP method (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`).
    pub fn method(&self) -> &'a str {
        self.method
    }

    /// URL path with any query string stripped.
    pub fn path(&self) -> &'a str {
        self.path
    }

    /// Raw URL query string (without the leading `?`), or empty if absent.
    pub fn query(&self) -> &'a str {
        self.query
    }

    /// Raw HTTP request body bytes.
    pub fn body(&self) -> &'a [u8] {
        self.body
    }

    /// Parse the request body as a JSON object and reject any field not in `allowed`.
    pub fn json_object(
        &self,
        allowed: &[&str],
    ) -> Result<serde_json::Map<String, Value>, Response> {
        parse_json_object(self.body, allowed)
    }

    /// Allow either an empty body or an empty JSON object `{}` (rejecting unknown fields).
    pub fn optional_empty_json_object(&self) -> Result<(), Response> {
        if self.body.is_empty() {
            return Ok(());
        }
        parse_json_object(self.body, &[]).map(|_| ())
    }

    /// Parse the query string and reject malformed, duplicate, or unlisted parameters.
    pub fn query_params(&self, allowed: &[&str]) -> Result<BTreeMap<String, String>, Response> {
        parse_query(self.query, allowed)
    }
}

/// Deep HTTP security seam guarding every `/map/*` and `/map/api/*` route.
#[derive(Clone, Debug)]
pub struct MapHttpGate {
    csp: String,
}

impl MapHttpGate {
    /// Construct a gate with the computed `Content-Security-Policy` header value.
    pub fn new(csp: String) -> Self {
        Self { csp }
    }

    /// Return the configured `Content-Security-Policy` header value.
    pub fn csp(&self) -> &str {
        &self.csp
    }

    /// Apply security headers to a buffered HTTP response, adding
    /// `Cache-Control: no-store` unless the response already sets `Cache-Control`
    /// (for example `.mbtiles` tiles using `private, max-age=300`).
    pub fn apply_headers(&self, mut response: Response) -> Response {
        let has_cache_control = response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"));
        if !has_cache_control {
            response
                .headers
                .push(("Cache-Control", "no-store".to_owned()));
        }
        response.headers.extend([
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", self.csp.clone()),
            ("Referrer-Policy", "no-referrer".into()),
        ]);
        response
    }

    /// Security and anti-buffering headers for `text/event-stream` responses.
    pub fn stream_headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Cache-Control", "no-store".into()),
            ("X-Accel-Buffering", "no".into()),
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", self.csp.clone()),
            ("Referrer-Policy", "no-referrer".into()),
        ]
    }

    /// Enforce method allowlist, mTLS device admission, optional admin gating,
    /// and automatic mutating-route same-origin JSON CSRF checks.
    ///
    /// Returns either a verified [`AuthenticatedCtx`] or a fully header-wrapped
    /// error [`Response`].
    pub fn authenticate<'a>(
        &self,
        devices: &Store,
        request: &'a Request,
        policy: RoutePolicy,
    ) -> Result<AuthenticatedCtx<'a>, Response> {
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((request.target.as_str(), ""));
        if !policy.allowed_methods.contains(&request.method.as_str()) {
            return Err(self.apply_headers(Response::empty(405)));
        }

        let actor = match request.authorized_device(devices) {
            Ok(id) => id,
            Err(err) => {
                let (status, message, outcome) = if request.verified_client_leaf.is_none() {
                    (
                        401,
                        "Select an enrolled Rusty TAK client certificate in your browser.",
                        "unauthenticated",
                    )
                } else if err.kind() == io::ErrorKind::PermissionDenied {
                    (
                        403,
                        "This certificate does not have access to Rusty TAK.",
                        "forbidden",
                    )
                } else {
                    (
                        503,
                        "Rusty TAK authorization is temporarily unavailable.",
                        "unavailable",
                    )
                };
                let peer = request.verified_client_leaf.as_deref().map(identity);
                match policy.access_audit {
                    AccessAudit::None => {}
                    AccessAudit::OperatorAccess => {
                        if status == 401 {
                            crate::audit::record("operator_access", outcome, None, None);
                        } else {
                            crate::audit::record(
                                "operator_access",
                                outcome,
                                peer.as_deref(),
                                peer.as_deref(),
                            );
                        }
                    }
                    AccessAudit::SseStream => {
                        if status == 401 {
                            crate::audit::record("sse_stream", outcome, None, None);
                        } else {
                            crate::audit::record("sse_stream", outcome, peer.as_deref(), None);
                        }
                    }
                }
                let mut response = Response::empty(status);
                if policy.html_error_body {
                    response.body = message.as_bytes().to_vec();
                }
                return Err(self.apply_headers(response));
            }
        };

        let is_admin = if policy.require_admin {
            match devices.is_admin(&actor) {
                Ok(true) => true,
                Ok(false) => {
                    crate::audit::record(
                        "operator_access",
                        "forbidden",
                        Some(&actor),
                        Some(&actor),
                    );
                    return Err(self
                        .apply_headers(error_response(403, "Administrator access is required.")));
                }
                Err(_) => {
                    crate::audit::record(
                        "operator_access",
                        "unavailable",
                        Some(&actor),
                        Some(&actor),
                    );
                    return Err(self.apply_headers(error_response(
                        503,
                        "Rusty TAK authorization is temporarily unavailable.",
                    )));
                }
            }
        } else {
            false
        };

        if is_mutating(&request.method) && !is_same_origin_json(request) {
            match policy.csrf_audit {
                CsrfAudit::None => {}
                CsrfAudit::OperatorRequest => {
                    crate::audit::record("operator_request", "csrf_rejected", None, Some(&actor));
                }
                CsrfAudit::GeofenceRule => {
                    crate::audit::record(
                        "geofence_rule",
                        "csrf_rejected",
                        Some(&actor),
                        Some(&actor),
                    );
                }
                CsrfAudit::GeofenceAck => {
                    crate::audit::record(
                        "geofence_ack",
                        "csrf_rejected",
                        Some(&actor),
                        Some(&actor),
                    );
                }
            }
            return Err(self.apply_headers(error_response(403, "Cross-origin request refused.")));
        }

        Ok(AuthenticatedCtx {
            actor,
            is_admin,
            method: &request.method,
            path,
            query,
            body: &request.body,
        })
    }

    /// Authenticate and CSRF-verify `request`, invoke `handler` with the typed
    /// [`AuthenticatedCtx`], and attach security headers to every response.
    pub fn dispatch(
        &self,
        devices: &Store,
        request: &Request,
        policy: RoutePolicy,
        handler: impl FnOnce(&AuthenticatedCtx<'_>) -> Response,
    ) -> Response {
        match self.authenticate(devices, request, policy) {
            Ok(ctx) => self.apply_headers(handler(&ctx)),
            Err(response) => response,
        }
    }
}

fn is_mutating(method: &str) -> bool {
    !matches!(method, "GET" | "HEAD")
}

fn is_same_origin_json(request: &Request) -> bool {
    let same_origin = request
        .header("host")
        .zip(request.header("origin"))
        .is_some_and(|(host, origin)| origin.strip_prefix("https://") == Some(host));
    let json_body = request
        .header("content-type")
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    same_origin && json_body
}

/// Serialize a JSON body with `Content-Type: application/json`.
pub fn json_response(status: u16, body: Value) -> Response {
    Response {
        status,
        content_type: "application/json",
        body: body.to_string().into_bytes(),
        headers: vec![],
    }
}

/// Serialize a standard `{ "error": "..." }` JSON error response.
pub fn error_response(status: u16, message: &str) -> Response {
    json_response(status, json!({ "error": message }))
}

/// Strict percent-decoder rejecting malformed hex escapes and invalid UTF-8.
pub fn percent_decode(raw: &str, form: bool) -> Result<String, Response> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => {
                let (Some(a), Some(b)) = (bytes.next(), bytes.next()) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                    return Err(error_response(400, "Invalid percent-encoding."));
                }
                let hex = [a, b];
                let Ok(s) = std::str::from_utf8(&hex) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                let Ok(val) = u8::from_str_radix(s, 16) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                out.push(val);
            }
            b'+' if form => out.push(b' '),
            other => out.push(other),
        }
    }
    String::from_utf8(out).map_err(|_| error_response(400, "Invalid UTF-8 in URL."))
}

/// Parse a URL query string with strict allowlist and duplicate-key rejection.
pub fn parse_query(query: &str, allowed: &[&str]) -> Result<BTreeMap<String, String>, Response> {
    let mut params = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let Some((raw_key, raw_value)) = pair.split_once('=') else {
            return Err(error_response(400, "Malformed query parameter."));
        };
        let key = percent_decode(raw_key, true)?;
        if !allowed.contains(&key.as_str()) {
            return Err(error_response(400, "Unexpected query parameter."));
        }
        let value = percent_decode(raw_value, true)?;
        if params.insert(key, value).is_some() {
            return Err(error_response(400, "Duplicate query parameter."));
        }
    }
    Ok(params)
}

/// Parse a JSON object body and reject non-object payloads or unknown fields.
pub fn parse_json_object(
    body: &[u8],
    allowed: &[&str],
) -> Result<serde_json::Map<String, Value>, Response> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(error_response(400, "Send a JSON object."));
    };
    if fields.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(error_response(400, "Unexpected field."));
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn insert_device(store: &Store, id: &str) {
        let db = store.connect(true).unwrap();
        db.execute("INSERT INTO devices(id, enabled) VALUES (?1, 1)", [id])
            .unwrap();
    }

    fn test_store() -> (tempfile::TempDir, Store, Vec<u8>, String, Vec<u8>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(&dir.path().join("devices.sqlite")).unwrap();
        let viewer_leaf = b"viewer-cert-der-bytes".to_vec();
        let viewer_id = identity(&viewer_leaf);
        insert_device(&store, &viewer_id);

        let admin_leaf = b"admin-cert-der-bytes".to_vec();
        let admin_id = identity(&admin_leaf);
        insert_device(&store, &admin_id);
        store.set_admin(&admin_id, true).unwrap();

        (dir, store, viewer_leaf, viewer_id, admin_leaf, admin_id)
    }

    fn header<'a>(resp: &'a Response, name: &str) -> Option<&'a str> {
        resp.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn req(
        method: &str,
        target: &str,
        headers: Vec<(&str, &str)>,
        body: &[u8],
        leaf: Option<&[u8]>,
    ) -> Request {
        Request {
            method: method.into(),
            target: target.into(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            body: body.to_vec(),
            verified_client_leaf: leaf.map(|b| b.to_vec()),
        }
    }

    const MUTATING_POLICY: RoutePolicy = RoutePolicy {
        allowed_methods: &["GET", "POST", "PUT", "PATCH", "DELETE"],
        require_admin: false,
        html_error_body: false,
        access_audit: AccessAudit::None,
        csrf_audit: CsrfAudit::GeofenceRule,
    };

    const ADMIN_POLICY: RoutePolicy = RoutePolicy {
        allowed_methods: &["GET", "POST", "PUT", "DELETE"],
        require_admin: true,
        html_error_body: false,
        access_audit: AccessAudit::OperatorAccess,
        csrf_audit: CsrfAudit::OperatorRequest,
    };

    #[test]
    fn enforces_automatic_csrf_on_all_mutating_methods_before_handler_runs() {
        let (_dir, store, viewer_leaf, viewer_id, _, _) = test_store();
        let gate = MapHttpGate::new("default-src 'none'".into());

        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            // Missing Origin
            let invoked = AtomicBool::new(false);
            let r = req(
                method,
                "/map/api/geofences",
                vec![
                    ("Host", "localhost:8444"),
                    ("Content-Type", "application/json"),
                ],
                b"{}",
                Some(&viewer_leaf),
            );
            let resp = gate.dispatch(&store, &r, MUTATING_POLICY, |_| {
                invoked.store(true, Ordering::SeqCst);
                json_response(200, json!({ "ok": true }))
            });
            assert_eq!(resp.status, 403, "{method} missing Origin");
            assert!(
                !invoked.load(Ordering::SeqCst),
                "{method} must not invoke handler"
            );
            assert_eq!(header(&resp, "Cache-Control"), Some("no-store"));
            assert_eq!(
                header(&resp, "Content-Security-Policy"),
                Some("default-src 'none'")
            );

            // Mismatched Origin
            let r = req(
                method,
                "/map/api/geofences",
                vec![
                    ("Host", "localhost:8444"),
                    ("Origin", "https://evil.example"),
                    ("Content-Type", "application/json"),
                ],
                b"{}",
                Some(&viewer_leaf),
            );
            let resp = gate.dispatch(&store, &r, MUTATING_POLICY, |_| {
                invoked.store(true, Ordering::SeqCst);
                json_response(200, json!({ "ok": true }))
            });
            assert_eq!(resp.status, 403, "{method} cross-origin");
            assert!(!invoked.load(Ordering::SeqCst));

            // Wrong Content-Type
            let r = req(
                method,
                "/map/api/geofences",
                vec![
                    ("Host", "localhost:8444"),
                    ("Origin", "https://localhost:8444"),
                    ("Content-Type", "text/plain"),
                ],
                b"{}",
                Some(&viewer_leaf),
            );
            let resp = gate.dispatch(&store, &r, MUTATING_POLICY, |_| {
                invoked.store(true, Ordering::SeqCst);
                json_response(200, json!({ "ok": true }))
            });
            assert_eq!(resp.status, 403, "{method} wrong Content-Type");
            assert!(!invoked.load(Ordering::SeqCst));

            // Valid same-origin JSON (with charset parameter) passes and provides actor
            let r = req(
                method,
                "/map/api/geofences",
                vec![
                    ("Host", "localhost:8444"),
                    ("Origin", "https://localhost:8444"),
                    ("Content-Type", "application/json; charset=utf-8"),
                ],
                b"{}",
                Some(&viewer_leaf),
            );
            let resp = gate.dispatch(&store, &r, MUTATING_POLICY, |ctx| {
                assert_eq!(ctx.actor(), viewer_id);
                assert_eq!(ctx.method(), method);
                assert!(!ctx.is_admin());
                invoked.store(true, Ordering::SeqCst);
                json_response(200, json!({ "ok": true }))
            });
            assert_eq!(resp.status, 200, "{method} valid same-origin JSON");
            assert!(invoked.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn enforces_auth_admin_role_and_method_allowlist() {
        let (_dir, store, viewer_leaf, _, admin_leaf, admin_id) = test_store();
        let gate = MapHttpGate::new("default-src 'self'".into());

        // Method not allowed returns 405 before auth
        let r = req("PATCH", "/map/api/admin/devices", vec![], b"{}", None);
        let resp = gate.dispatch(&store, &r, ADMIN_POLICY, |_| unreachable!());
        assert_eq!(resp.status, 405);
        assert_eq!(header(&resp, "Cache-Control"), Some("no-store"));

        // Unauthenticated -> 401
        let r = req("GET", "/map/api/admin/status", vec![], b"", None);
        let resp = gate.dispatch(&store, &r, ADMIN_POLICY, |_| unreachable!());
        assert_eq!(resp.status, 401);

        // Unregistered peer -> 403
        let r = req(
            "GET",
            "/map/api/admin/status",
            vec![],
            b"",
            Some(b"stranger"),
        );
        let resp = gate.dispatch(&store, &r, ADMIN_POLICY, |_| unreachable!());
        assert_eq!(resp.status, 403);

        // Enabled non-admin -> 403 on admin route
        let r = req(
            "GET",
            "/map/api/admin/status",
            vec![],
            b"",
            Some(&viewer_leaf),
        );
        let resp = gate.dispatch(&store, &r, ADMIN_POLICY, |_| unreachable!());
        assert_eq!(resp.status, 403);
        let body: Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(body["error"], "Administrator access is required.");

        // Admin passes GET without Origin header and sees is_admin == true
        let r = req(
            "GET",
            "/map/api/admin/status",
            vec![],
            b"",
            Some(&admin_leaf),
        );
        let resp = gate.dispatch(&store, &r, ADMIN_POLICY, |ctx| {
            assert_eq!(ctx.actor(), admin_id);
            assert!(ctx.is_admin());
            json_response(200, json!({ "ok": true }))
        });
        assert_eq!(resp.status, 200);
        assert_eq!(header(&resp, "Cache-Control"), Some("no-store"));
        assert_eq!(header(&resp, "X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(header(&resp, "Referrer-Policy"), Some("no-referrer"));
    }

    #[test]
    fn preserves_explicit_tile_cache_control_and_enforces_strict_decoding() {
        let (_dir, store, viewer_leaf, _, _, _) = test_store();
        let gate = MapHttpGate::new("default-src 'none'".into());
        let get_policy = RoutePolicy {
            allowed_methods: &["GET"],
            require_admin: false,
            html_error_body: false,
            access_audit: AccessAudit::None,
            csrf_audit: CsrfAudit::None,
        };

        // Explicit Cache-Control on .mbtiles tile is preserved (not overwritten with no-store)
        let r = req("GET", "/map/tiles/1/0/0", vec![], b"", Some(&viewer_leaf));
        let resp = gate.dispatch(&store, &r, get_policy, |_| Response {
            status: 200,
            content_type: "image/png",
            body: vec![1, 2, 3],
            headers: vec![(
                "Cache-Control",
                crate::mbtiles::TILE_CACHE_CONTROL.to_owned(),
            )],
        });
        assert_eq!(resp.status, 200);
        assert_eq!(header(&resp, "Cache-Control"), Some("private, max-age=300"));
        assert_eq!(
            resp.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
                .count(),
            1
        );

        // Strict JSON decoding rejects unknown fields and non-objects
        assert_eq!(
            parse_json_object(br#"{"a":1,"extra":2}"#, &["a"])
                .unwrap_err()
                .status,
            400
        );
        assert_eq!(parse_json_object(b"[]", &["a"]).unwrap_err().status, 400);
        assert!(parse_json_object(br#"{"a":1}"#, &["a"]).is_ok());

        // Strict query decoding rejects unknown, malformed, and duplicate params
        assert_eq!(
            parse_query("foo=1&bar=2", &["foo"]).unwrap_err().status,
            400
        );
        assert_eq!(
            parse_query("foo=1&foo=2", &["foo"]).unwrap_err().status,
            400
        );
        assert_eq!(
            parse_query("novalue", &["novalue"]).unwrap_err().status,
            400
        );
        assert_eq!(parse_query("foo=%ZZ", &["foo"]).unwrap_err().status, 400);
        let parsed = parse_query("foo=a+b%20c", &["foo"]).ok().unwrap();
        assert_eq!(parsed.get("foo").map(String::as_str), Some("a b c"));
    }
}
