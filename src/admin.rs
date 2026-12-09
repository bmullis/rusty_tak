//! Local operator HTTPS surface. Device certificates never grant operator rights.
use crate::{
    device,
    https::{Request, Response},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub struct Admin {
    devices: device::Store,
    store_path: PathBuf,
    operators: HashMap<String, String>,
}

impl Admin {
    /// Explicit operator startup adds a local-user registry to the existing policy store.
    /// Configuration maps SHA-256 digests of random bearer tokens to admin/non-admin roles.
    pub fn open(store: &Path, operators: &Path) -> io::Result<Self> {
        let operators: HashMap<String, String> =
            serde_json::from_slice(&std::fs::read(operators)?).map_err(error)?;
        if operators.is_empty()
            || operators.iter().any(|(id, role)| {
                id.len() != 64
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    || !matches!(role.as_str(), "admin" | "non-admin")
            })
        {
            return Err(error("invalid operator configuration"));
        }
        let devices = device::Store::open(store)?;
        devices.connect(true)?.execute_batch("CREATE TABLE IF NOT EXISTS local_users (name TEXT PRIMARY KEY, device TEXT NOT NULL UNIQUE REFERENCES devices(id));").map_err(error)?;
        Ok(Self {
            devices,
            store_path: store.into(),
            operators,
        })
    }

    pub fn handle(&self, request: Request) -> Response {
        let mut response = self.route(&request);
        response.headers.extend([
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'".into()),
            ("Referrer-Policy", "no-referrer".into()),
        ]);
        response
    }

    fn route(&self, request: &Request) -> Response {
        if request.method == "GET" {
            let asset = match request.target.as_str() {
                "/admin" => Some(("text/html; charset=utf-8", include_str!("admin/index.html"))),
                "/admin/app.js" => Some(("text/javascript", include_str!("admin/app.js"))),
                "/admin/style.css" => Some(("text/css", include_str!("admin/style.css"))),
                _ => None,
            };
            if let Some((content_type, body)) = asset {
                return Response {
                    status: 200,
                    content_type,
                    body: body.as_bytes().to_vec(),
                    headers: vec![],
                };
            }
        }
        if !request.target.starts_with("/admin/api/") {
            return Response::empty(404);
        }
        let actor = request
            .header("authorization")
            .and_then(|s| s.strip_prefix("Bearer "))
            .filter(|s| s.len() >= 32 && s.len() <= 256)
            .map(|s| device::identity(s.as_bytes()));
        let role = actor.as_ref().and_then(|id| self.operators.get(id));
        if role.map(String::as_str) != Some("admin") {
            crate::audit::record(
                "operator_access",
                if role.is_some() {
                    "forbidden"
                } else {
                    "unauthenticated"
                },
                None,
                actor.as_deref(),
            );
            return Response::empty(if role.is_some() { 403 } else { 401 });
        }
        let actor = actor.as_deref().unwrap();
        // Explicit bearer headers (no cookies) and JSON-only mutations prevent cross-site forms.
        if request.method != "GET" && request.header("content-type") != Some("application/json") {
            return Response::empty(400);
        }
        let result = self.api(request, actor);
        match result {
            Ok(response) => response,
            Err(_) => {
                crate::audit::record("operator_request", "rejected", None, Some(actor));
                Response::empty(400)
            }
        }
    }

    fn api(&self, request: &Request, actor: &str) -> io::Result<Response> {
        if request.method == "GET" && request.target == "/admin/api/users" {
            let db = self.devices.connect(false)?;
            let mut query = db.prepare("SELECT u.name, u.device, d.enabled FROM local_users u JOIN devices d ON d.id=u.device ORDER BY u.name").map_err(error)?;
            let users = query
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                })
                .map_err(error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(error)?;
            let mut list = vec![];
            for (name, id, enabled) in users {
                let mut groups = db.prepare("SELECT channel, send, receive FROM memberships WHERE device=?1 ORDER BY channel").map_err(error)?;
                let groups = groups.query_map([&id], |r| Ok(json!({"name":r.get::<_,String>(0)?, "send":r.get::<_,bool>(1)?, "receive":r.get::<_,bool>(2)?}))).map_err(error)?.collect::<Result<Vec<_>,_>>().map_err(error)?;
                list.push(json!({"name":name,"id":id,"enabled":enabled,"groups":groups}));
            }
            crate::audit::record("operator_read", "allowed", None, Some(actor));
            return Ok(Response {
                status: 200,
                content_type: "application/json",
                body: serde_json::to_vec(&list).map_err(error)?,
                headers: vec![],
            });
        }
        let body: Value = serde_json::from_slice(&request.body).map_err(error)?;
        let text = |key: &str| {
            body.get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| error("missing field"))
        };
        let name = text("name")?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(error("invalid local name"));
        }
        if request.method == "POST" && request.target == "/admin/api/users" {
            let certs = rustls_pemfile::certs(&mut std::io::Cursor::new(text("certificate")?))
                .collect::<Result<Vec<_>, _>>()?;
            if certs.len() != 1 {
                return Err(error("one certificate required"));
            }
            x509_parser::parse_x509_certificate(certs[0].as_ref()).map_err(error)?;
            let id = device::identity(certs[0].as_ref());
            let mut db = self.devices.connect(true)?;
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            // Existing identities (including enrolled scopes) cannot be claimed or re-enabled.
            tx.execute("INSERT INTO devices(id,enabled) VALUES (?1,1)", [&id])
                .map_err(error)?;
            tx.execute(
                "INSERT INTO local_users(name,device) VALUES (?1,?2)",
                params![name, id],
            )
            .map_err(error)?;
            tx.commit().map_err(error)?;
            crate::audit::record("device_create", "enabled", Some(&id), Some(actor));
            return Ok(Response::empty(204));
        }
        if request.method == "PUT" && request.target == "/admin/api/groups" {
            let id: String = self
                .devices
                .connect(false)?
                .query_row(
                    "SELECT device FROM local_users WHERE name=?1",
                    [name],
                    |r| r.get(0),
                )
                .optional()
                .map_err(error)?
                .ok_or_else(|| error("unknown local user"))?;
            let group = text("group")?;
            let mode = text("mode")?;
            // Reuse the same validation, atomic policy update and audit action as the CLI.
            crate::channel::command(&[
                "set".into(),
                "--store".into(),
                self.store_path.to_string_lossy().into(),
                "--name".into(),
                group.into(),
                "--id".into(),
                id.clone(),
                "--mode".into(),
                mode.into(),
            ])?;
            crate::audit::record("operator_groups", "committed", Some(&id), Some(actor));
            return Ok(Response::empty(204));
        }
        Ok(Response::empty(404))
    }
}

pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: admin --bind 127.0.0.1:PORT --cert SERVER.pem --key SERVER.key --client-ca CA.pem --device-store PATH --operators PATH";
    let mut options = HashMap::new();
    for pair in args.chunks(2) {
        if pair.len() != 2
            || ![
                "--bind",
                "--cert",
                "--key",
                "--client-ca",
                "--device-store",
                "--operators",
            ]
            .contains(&pair[0].as_str())
            || options.insert(pair[0].as_str(), pair[1].as_str()).is_some()
        {
            return Err(error(usage));
        }
    }
    if options.len() != 6 {
        return Err(error(usage));
    }
    let admin = Admin::open(
        Path::new(options["--device-store"]),
        Path::new(options["--operators"]),
    )?;
    let (listener, config) = crate::https::bind(
        options["--bind"].parse().map_err(error)?,
        Path::new(options["--cert"]),
        Path::new(options["--key"]),
        Path::new(options["--client-ca"]),
    )?;
    crate::audit::configuration(&std::fs::read(options["--operators"])?);
    println!("Admin listening on {}", listener.local_addr()?);
    crate::https::serve(listener, config, move |request| admin.handle(request))
}
