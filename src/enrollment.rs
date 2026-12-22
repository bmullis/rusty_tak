//! Scoped enrollment credentials and atomic certificate authorization.
use crate::{
    device::{self, Store},
    directory,
    https::{Request, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{
    CertificateParams, CertificateSigningRequestParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, Issuer, KeyPair, KeyUsagePurpose,
};
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{io, num::NonZeroU32, path::Path};
use time::{Duration, OffsetDateTime};

fn error(_: impl std::fmt::Display) -> io::Error {
    io::Error::other("enrollment operation failed")
}
pub(crate) fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
fn iterations() -> NonZeroU32 {
    NonZeroU32::new(100_000).unwrap()
}

/// Explicit opt-in schema extension: existing RT-08 databases and readers remain compatible.
pub(crate) fn initialize(store: &Store) -> io::Result<()> {
    store.connect(true)?.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS enrollment_scopes (name TEXT PRIMARY KEY, uid TEXT NOT NULL UNIQUE, salt BLOB NOT NULL, verifier BLOB NOT NULL, expires INTEGER NOT NULL, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
        CREATE TABLE IF NOT EXISTS enrolled_certificates (id TEXT PRIMARY KEY, scope TEXT NOT NULL REFERENCES enrollment_scopes(name));
        CREATE TABLE IF NOT EXISTS enrollment_directory_scopes (scope TEXT PRIMARY KEY REFERENCES enrollment_scopes(name), dn TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS enrollment_scope_channels (scope TEXT NOT NULL REFERENCES enrollment_scopes(name), channel TEXT NOT NULL REFERENCES channels(name), send INTEGER NOT NULL CHECK(send IN (0,1)), receive INTEGER NOT NULL CHECK(receive IN (0,1)), PRIMARY KEY(scope, channel));
        COMMIT;").map_err(error)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChannelGrantSpec {
    pub(crate) channel: String,
    pub(crate) access: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnrollmentTemplate {
    pub(crate) name: String,
    pub(crate) created_at: i64,
    pub(crate) channels: Vec<ChannelGrantSpec>,
}

#[derive(Clone, Debug)]
pub(crate) struct BatchGrantInput {
    pub(crate) name: String,
    pub(crate) uid: String,
    pub(crate) expires: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct BatchGrantCreated {
    pub(crate) name: String,
    pub(crate) uid: String,
    pub(crate) expires: i64,
    pub(crate) secret: String,
}

fn parse_grant_access(access: &str) -> io::Result<(bool, bool)> {
    match access {
        "send" => Ok((true, false)),
        "receive" => Ok((false, true)),
        "both" => Ok((true, true)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "template channel access must be send, receive, or both",
        )),
    }
}

fn access_label(send: bool, receive: bool) -> &'static str {
    match (send, receive) {
        (true, true) => "both",
        (true, false) => "send",
        (false, true) => "receive",
        (false, false) => "none",
    }
}

fn ensure_template_tables(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS enrollment_templates (
             name TEXT PRIMARY KEY,
             created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS enrollment_template_channels (
             template TEXT NOT NULL REFERENCES enrollment_templates(name) ON DELETE CASCADE,
             channel TEXT NOT NULL REFERENCES channels(name),
             send INTEGER NOT NULL CHECK(send IN (0,1)),
             receive INTEGER NOT NULL CHECK(receive IN (0,1)),
             PRIMARY KEY(template, channel)
         );",
    )
}

pub(crate) fn list_templates(store: &Store) -> io::Result<Vec<EnrollmentTemplate>> {
    let db = store.connect(false)?;
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_templates')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !exists {
        return Ok(Vec::new());
    }
    let has_channels: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_template_channels')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    let mut channels_by_tpl = std::collections::HashMap::<String, Vec<ChannelGrantSpec>>::new();
    if has_channels {
        let mut stmt = db
            .prepare(
                "SELECT template, channel, send, receive FROM enrollment_template_channels ORDER BY template, channel",
            )
            .map_err(error)?;
        for row in stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })
            .map_err(error)?
        {
            let (tpl, ch, send, receive) = row.map_err(error)?;
            channels_by_tpl
                .entry(tpl)
                .or_default()
                .push(ChannelGrantSpec {
                    channel: ch,
                    access: access_label(send, receive).to_owned(),
                });
        }
    }
    let mut stmt = db
        .prepare("SELECT name, created_at FROM enrollment_templates ORDER BY name")
        .map_err(error)?;
    let mut templates = Vec::new();
    for row in stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(error)?
    {
        let (name, created_at) = row.map_err(error)?;
        let channels = channels_by_tpl.remove(&name).unwrap_or_default();
        templates.push(EnrollmentTemplate {
            name,
            created_at,
            channels,
        });
    }
    Ok(templates)
}

pub(crate) fn create_template(
    store: &Store,
    name: &str,
    channels: &[ChannelGrantSpec],
) -> io::Result<EnrollmentTemplate> {
    crate::channel::validate_name(name)?;
    if channels.is_empty() || channels.len() > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "provide between 1 and 64 channel grants for a template",
        ));
    }
    let mut parsed = Vec::with_capacity(channels.len());
    let mut seen = std::collections::HashSet::with_capacity(channels.len());
    for spec in channels {
        crate::channel::validate_name(&spec.channel)?;
        if !seen.insert(spec.channel.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate channel in template",
            ));
        }
        let (send, receive) = parse_grant_access(&spec.access)?;
        parsed.push((spec.channel.clone(), send, receive, spec.access.clone()));
    }
    parsed.sort_by(|a, b| a.0.cmp(&b.0));

    let created_at = OffsetDateTime::now_utc().unix_timestamp();
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)?;
    ensure_template_tables(&tx).map_err(error)?;
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM enrollment_templates WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )
        .map_err(error)?;
    if exists {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an enrollment template with this name already exists",
        ));
    }
    for (ch, _, _, _) in &parsed {
        let ch_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
                [ch],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !ch_exists {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown channel in template",
            ));
        }
    }
    tx.execute(
        "INSERT INTO enrollment_templates(name, created_at) VALUES (?1, ?2)",
        params![name, created_at],
    )
    .map_err(error)?;
    for (ch, send, receive, _) in &parsed {
        tx.execute(
            "INSERT INTO enrollment_template_channels(template, channel, send, receive) VALUES (?1, ?2, ?3, ?4)",
            params![name, ch, send, receive],
        )
        .map_err(error)?;
    }
    tx.commit().map_err(error)?;
    Ok(EnrollmentTemplate {
        name: name.to_owned(),
        created_at,
        channels: parsed
            .into_iter()
            .map(|(channel, _, _, access)| ChannelGrantSpec { channel, access })
            .collect(),
    })
}

pub(crate) fn delete_template(store: &Store, name: &str) -> io::Result<()> {
    crate::channel::validate_name(name)?;
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)?;
    let has_table: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_templates')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !has_table {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown enrollment template",
        ));
    }
    let deleted = tx
        .execute("DELETE FROM enrollment_templates WHERE name = ?1", [name])
        .map_err(error)?;
    if deleted == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown enrollment template",
        ));
    }
    tx.commit().map_err(error)?;
    Ok(())
}

/// Atomically create `1..=50` local enrollment grants in a single SQLite `Immediate`
/// transaction, optionally attaching channel grants from a named template and/or
/// explicit channel list. Plaintext secrets are returned once and never stored;
/// `admin_roles` is never touched.
pub(crate) fn create_batch_grants(
    store: &Store,
    grants: &[BatchGrantInput],
    template_name: Option<&str>,
    explicit_channels: &[ChannelGrantSpec],
) -> io::Result<(Vec<BatchGrantCreated>, Vec<ChannelGrantSpec>)> {
    if grants.is_empty() || grants.len() > 50 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "provide between 1 and 50 enrollment grants per batch",
        ));
    }
    if let Some(tpl) = template_name {
        crate::channel::validate_name(tpl)?;
    }
    let mut seen_names = std::collections::HashSet::with_capacity(grants.len());
    let mut seen_uids = std::collections::HashSet::with_capacity(grants.len());
    for g in grants {
        if !valid(&g.name) || !valid(&g.uid) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "name and uid must be 1-128 ASCII letters, digits, dots, underscores or hyphens",
            ));
        }
        if !seen_names.insert(g.name.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate grant name in batch",
            ));
        }
        if !seen_uids.insert(g.uid.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate client UID in batch",
            ));
        }
    }
    if explicit_channels.len() > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "too many channel grants specified",
        ));
    }
    let mut parsed_explicit = Vec::with_capacity(explicit_channels.len());
    let mut seen_ch = std::collections::HashSet::with_capacity(explicit_channels.len());
    for spec in explicit_channels {
        crate::channel::validate_name(&spec.channel)?;
        if !seen_ch.insert(spec.channel.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate channel in batch request",
            ));
        }
        let (send, receive) = parse_grant_access(&spec.access)?;
        parsed_explicit.push((spec.channel.clone(), send, receive));
    }

    // Derive random secrets and PBKDF2-HMAC-SHA256 verifiers before holding the SQLite write lock.
    let mut prepared = Vec::with_capacity(grants.len());
    for g in grants {
        let secret = generate_secret()?;
        let mut salt = [0u8; 16];
        SystemRandom::new().fill(&mut salt).map_err(error)?;
        let mut verifier = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            iterations(),
            &salt,
            secret.as_bytes(),
            &mut verifier,
        );
        prepared.push((g, secret, salt, verifier));
    }

    initialize(store)?;
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)?;

    let mut effective_channels = std::collections::BTreeMap::<String, (bool, bool)>::new();
    if let Some(tpl) = template_name {
        let has_templates: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_templates')",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !has_templates {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown enrollment template",
            ));
        }
        let tpl_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM enrollment_templates WHERE name = ?1)",
                [tpl],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !tpl_exists {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown enrollment template",
            ));
        }
        let mut stmt = tx
            .prepare("SELECT channel, send, receive FROM enrollment_template_channels WHERE template = ?1")
            .map_err(error)?;
        for row in stmt
            .query_map([tpl], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .map_err(error)?
        {
            let (ch, send, receive) = row.map_err(error)?;
            effective_channels.insert(ch, (send, receive));
        }
    }
    for (ch, send, receive) in parsed_explicit {
        effective_channels.insert(ch, (send, receive));
    }
    for ch in effective_channels.keys() {
        let ch_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
                [ch],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !ch_exists {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown channel"));
        }
    }

    for (g, _, _, _) in &prepared {
        let duplicate: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM enrollment_scopes WHERE name = ?1 OR uid = ?2)",
                params![g.name, g.uid],
                |r| r.get(0),
            )
            .map_err(error)?;
        if duplicate {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "an enrollment grant with one of these names or client UIDs already exists",
            ));
        }
    }

    let mut created = Vec::with_capacity(prepared.len());
    for (g, secret, salt, verifier) in prepared {
        tx.execute(
            "INSERT INTO enrollment_scopes(name,uid,salt,verifier,expires,enabled) VALUES (?1,?2,?3,?4,?5,1)",
            params![g.name, g.uid, salt, verifier, g.expires],
        )
        .map_err(error)?;
        for (ch, (send, receive)) in &effective_channels {
            tx.execute(
                "INSERT INTO enrollment_scope_channels(scope, channel, send, receive) VALUES (?1, ?2, ?3, ?4)",
                params![g.name, ch, send, receive],
            )
            .map_err(error)?;
        }
        created.push(BatchGrantCreated {
            name: g.name.clone(),
            uid: g.uid.clone(),
            expires: g.expires,
            secret,
        });
    }
    tx.commit().map_err(error)?;

    let channel_specs: Vec<ChannelGrantSpec> = effective_channels
        .into_iter()
        .map(|(channel, (send, receive))| ChannelGrantSpec {
            channel,
            access: access_label(send, receive).to_owned(),
        })
        .collect();
    Ok((created, channel_specs))
}

/// Generate a fresh 256-bit (64 lowercase hex char) one-time enrollment token.
pub(crate) fn generate_secret() -> io::Result<String> {
    let mut raw = [0u8; 32];
    SystemRandom::new().fill(&mut raw).map_err(error)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Create a local enrollment grant with a PBKDF2-HMAC-SHA256 verifier.
/// Never stores plaintext secrets and never confers admin privileges.
pub(crate) fn create_local_grant(
    store: &Store,
    name: &str,
    uid: &str,
    secret: &str,
    expires: i64,
) -> io::Result<()> {
    if !valid(name) || !valid(uid) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "name and uid must be 1-128 ASCII letters, digits, dots, underscores or hyphens",
        ));
    }
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "secret must be a generated 64-character hex token",
        ));
    }
    initialize(store)?;
    let mut salt = [0; 16];
    SystemRandom::new().fill(&mut salt).map_err(error)?;
    let mut verifier = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations(),
        &salt,
        secret.as_bytes(),
        &mut verifier,
    );
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)?;
    let duplicate: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM enrollment_scopes WHERE name = ?1 OR uid = ?2)",
            params![name, uid],
            |r| r.get(0),
        )
        .map_err(error)?;
    if duplicate {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an enrollment grant with this name or client UID already exists",
        ));
    }
    tx.execute(
        "INSERT INTO enrollment_scopes(name,uid,salt,verifier,expires,enabled) VALUES (?1,?2,?3,?4,?5,1)",
        params![name, uid, salt, verifier, expires],
    )
    .map_err(error)?;
    tx.commit().map_err(error)?;
    Ok(())
}

/// Disable an enrollment grant and any certificates enrolled under it.
/// When `actor_guard` is provided, refuses to disable a scope that issued the actor's own certificate.
pub(crate) fn disable_scope(
    store: &Store,
    name: &str,
    actor_guard: Option<&str>,
) -> io::Result<()> {
    if !valid(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid enrollment grant name",
        ));
    }
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)?;
    let has_scopes: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_scopes')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !has_scopes {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown enrollment scope",
        ));
    }
    if let Some(actor) = actor_guard {
        let owns_actor: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM enrolled_certificates WHERE scope = ?1 AND id = ?2)",
                params![name, actor],
                |r| r.get(0),
            )
            .map_err(error)?;
        if owns_actor {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot disable the enrollment grant for your own admin certificate",
            ));
        }
    }
    if tx
        .execute(
            "UPDATE enrollment_scopes SET enabled=0 WHERE name=?1",
            [name],
        )
        .map_err(error)?
        == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown enrollment scope",
        ));
    }
    tx.execute(
        "UPDATE devices SET enabled=0 WHERE id IN (SELECT id FROM enrolled_certificates WHERE scope=?1)",
        [name],
    )
    .map_err(error)?;
    tx.commit().map_err(error)?;
    Ok(())
}

pub fn command(args: &[String]) -> io::Result<()> {
    let usage = || {
        io::Error::other(
            "Usage: enrollment grant --store PATH --name NAME --uid UID --secret-file PATH; enrollment grant-directory --store PATH --name NAME --uid UID --dn DN; enrollment disable --store PATH --name NAME",
        )
    };
    if args.len() < 5 || args[1] != "--store" || args[3] != "--name" || !valid(&args[4]) {
        return Err(usage());
    }
    let store = Store::open(Path::new(&args[2]))?;
    initialize(&store)?;
    match args[0].as_str() {
        "grant"
            if args.len() == 9
                && args[5] == "--uid"
                && args[7] == "--secret-file"
                && valid(&args[6]) =>
        {
            let secret = std::fs::read_to_string(&args[8]).map_err(error)?;
            let secret = secret.trim();
            // Operator supplies a freshly generated 256-bit hex token, never a human password.
            if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(io::Error::other(
                    "secret file must contain a generated 64-character hex token",
                ));
            }
            let expires = (OffsetDateTime::now_utc() + Duration::days(90)).unix_timestamp();
            create_local_grant(&store, &args[4], &args[6], secret, expires)?;
        }
        "disable" if args.len() == 5 => {
            disable_scope(&store, &args[4], None)?;
        }
        "grant-directory"
            if args.len() == 9 && args[5] == "--uid" && valid(&args[6]) && args[7] == "--dn" =>
        {
            let dn = &args[8];
            if dn.trim().is_empty() || dn.len() > 1024 || dn.chars().any(char::is_control) {
                return Err(io::Error::other("invalid enrollment directory DN"));
            }
            let mut db = store.connect(true)?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(error)?;
            tx.execute("INSERT INTO enrollment_scopes(name,uid,salt,verifier,expires,enabled) VALUES (?1,?2,X'',X'',?3,1)", params![args[4],args[6],(OffsetDateTime::now_utc()+Duration::days(90)).unix_timestamp()]).map_err(error)?;
            tx.execute(
                "INSERT INTO enrollment_directory_scopes(scope,dn) VALUES (?1,?2)",
                params![args[4], dn],
            )
            .map_err(error)?;
            tx.commit().map_err(error)?;
        }
        _ => return Err(usage()),
    }
    crate::audit::record(
        "enrollment_scope",
        if args[0] == "disable" {
            "disabled"
        } else {
            "granted"
        },
        Some(&device::identity(args[4].as_bytes())),
        None,
    );
    Ok(())
}

pub(crate) fn is_directory_enrolled(db: &Connection, id: &str) -> rusqlite::Result<bool> {
    let configured: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='enrollment_directory_scopes')",
        [],
        |r| r.get(0),
    )?;
    if !configured {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM enrolled_certificates c JOIN enrollment_directory_scopes s ON c.scope=s.scope WHERE c.id=?1)", [id], |r| r.get(0))
}

#[derive(PartialEq)]
struct Scope {
    uid: String,
    salt: Vec<u8>,
    verifier: Vec<u8>,
    expires: i64,
}

impl Scope {
    fn load(db: &Connection, name: &str) -> Result<Self, u16> {
        db.query_row(
            "SELECT uid,salt,verifier,expires FROM enrollment_scopes WHERE name=?1 AND enabled=1 AND expires>unixepoch()",
            [name],
            |r| Ok(Self { uid: r.get(0)?, salt: r.get(1)?, verifier: r.get(2)?, expires: r.get(3)? }),
        ).optional().map_err(|_| 500u16)?.ok_or(401)
    }
}

pub struct Enrollment {
    store: Store,
    issuer: Issuer<'static, KeyPair>,
    ca: String,
    ca_expires: OffsetDateTime,
}
impl Enrollment {
    pub fn new(store: Store, ca: &Path, key: &Path) -> io::Result<Self> {
        let ca_pem = std::fs::read_to_string(ca).map_err(error)?;
        let key =
            KeyPair::from_pem(&std::fs::read_to_string(key).map_err(error)?).map_err(error)?;
        let certs = rustls_pemfile::certs(&mut io::Cursor::new(ca_pem.as_bytes()))
            .collect::<io::Result<Vec<_>>>()?;
        if certs.len() != 1 {
            return Err(io::Error::other("enrollment requires one issuing CA"));
        }
        let (_, cert) = x509_parser::parse_x509_certificate(&certs[0]).map_err(error)?;
        if !cert.is_ca()
            || !cert.validity().is_valid()
            || cert.public_key().subject_public_key.data.as_ref() != key.public_key_raw()
            || !cert
                .key_usage()
                .map_err(error)?
                .is_some_and(|usage| usage.value.key_cert_sign())
        {
            return Err(io::Error::other("invalid enrollment CA or mismatched key"));
        }
        let ca_expires = OffsetDateTime::from_unix_timestamp(cert.validity().not_after.timestamp())
            .map_err(error)?;
        let issuer = Issuer::from_ca_cert_pem(&ca_pem, key).map_err(error)?;
        // A grant must have been explicitly provisioned before enabling the service.
        store
            .connect(false)?
            .prepare("SELECT name FROM enrollment_scopes")
            .map_err(error)?;
        Ok(Self {
            store,
            issuer,
            ca: STANDARD.encode(&certs[0]),
            ca_expires,
        })
    }

    pub fn handle(&self, request: Request) -> Response {
        if request.method == "GET" && request.target == "/Marti/api/tls/config" {
            return Response { status: 200, content_type: "application/xml", body: br#"<ns2:certificateConfig xmlns="http://bbn.com/marti/xml/config" xmlns:ns2="com.bbn.marti.config"><nameEntries><nameEntry name="O" value="Rusty TAK" /><nameEntry name="OU" value="Enrollment" /></nameEntries></ns2:certificateConfig>"#.to_vec(), headers: Vec::new() };
        }
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        if path == "/Marti/api/tls/profile/enrollment" {
            return if request.method == "GET" {
                Response::empty(204)
            } else {
                Response::empty(404)
            };
        }
        if request.method != "POST" || path != "/Marti/api/tls/signClient/v2" {
            return Response::empty(404);
        }
        match self.issue(&request, query) {
            Ok(cert) => {
                let accept = request.header("accept").unwrap_or("");
                let (content_type, body) = match accept {
                    "application/json" | "*/*" | "text/plain" => (
                        if accept == "text/plain" {
                            "text/plain"
                        } else {
                            "application/json"
                        },
                        format!(
                            "{{\"signedCert\":\"{cert}\",\"ca0\":\"{}\",\"ca1\":\"{}\"}}",
                            self.ca, self.ca
                        ),
                    ),
                    _ => (
                        "application/xml",
                        format!(
                            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<enrollment><signedCert>{cert}</signedCert><ca>{}</ca></enrollment>",
                            self.ca
                        ),
                    ),
                };
                Response {
                    status: 200,
                    content_type,
                    body: body.into_bytes(),
                    headers: Vec::new(),
                }
            }
            Err(status) => {
                crate::audit::record("enrollment", "denied_or_failed", None, None);
                Response::empty(status)
            }
        }
    }

    fn issue(&self, request: &Request, query: &str) -> Result<String, u16> {
        let authorization = request
            .header("authorization")
            .and_then(|s| s.strip_prefix("Basic "))
            .ok_or(401u16)?;
        let decoded = STANDARD.decode(authorization).map_err(|_| 401u16)?;
        let credentials = std::str::from_utf8(&decoded).map_err(|_| 401u16)?;
        let (name, secret) = credentials.split_once(':').ok_or(401u16)?;
        if !valid(name) || secret.is_empty() || secret.len() > 1024 {
            return Err(401);
        }
        let mut db = self.store.connect(true).map_err(|_| 500u16)?;
        let scope = Scope::load(&db, name)?;
        let directory_grant = if scope.verifier.is_empty() {
            let config = self.store.directory_config().ok_or(401u16)?;
            let dn: String = db
                .query_row(
                    "SELECT dn FROM enrollment_directory_scopes WHERE scope=?1",
                    [name],
                    |r| r.get(0),
                )
                .map_err(|_| 500u16)?;
            let grants = directory::authenticate(config, &dn, secret).map_err(|_| 401u16)?;
            Some((dn, grants))
        } else {
            if secret.len() != 64
                || pbkdf2::verify(
                    pbkdf2::PBKDF2_HMAC_SHA256,
                    iterations(),
                    &scope.salt,
                    secret.as_bytes(),
                    &scope.verifier,
                )
                .is_err()
            {
                return Err(401);
            }
            None
        };
        let mut requested_uid = None;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').ok_or(400u16)?;
            if matches!(key, "clientUid" | "clientUID") && requested_uid.replace(value).is_some() {
                return Err(400);
            }
        }
        if requested_uid != Some(scope.uid.as_str()) {
            return Err(403);
        }
        // LDAP I/O happens outside the write lock. Re-read the scope while
        // serializing issuance against operator disable and competing renewals.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| 500u16)?;
        if Scope::load(&tx, name)? != scope {
            return Err(401);
        }
        let disabled: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM enrolled_certificates c LEFT JOIN devices d ON c.id=d.id WHERE c.scope=?1 AND (d.enabled IS NULL OR d.enabled=0))", [name], |r| r.get(0)).map_err(|_| 500u16)?;
        if disabled {
            return Err(403);
        }
        let body = std::str::from_utf8(&request.body).map_err(|_| 400u16)?;
        let pem = if body.contains("-----BEGIN CERTIFICATE REQUEST-----") {
            body.to_owned()
        } else {
            // ATAK sends wrapped base64 with a final LF. Avoid an empty PEM
            // line before END, accepting only XML's trailing whitespace here.
            let body = body.trim_end_matches([' ', '\t', '\r', '\n']);
            if !body.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(byte, b'+' | b'/' | b'=' | b' ' | b'\t' | b'\r' | b'\n')
            }) {
                return Err(400);
            }
            format!(
                "-----BEGIN CERTIFICATE REQUEST-----\n{body}\n-----END CERTIFICATE REQUEST-----\n"
            )
        };
        let mut csr = CertificateSigningRequestParams::from_pem(&pem).map_err(|_| 400u16)?;
        // CSR proves possession of its key, but cannot grant a CA, SAN or another identity.
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, name);
        let now = OffsetDateTime::now_utc();
        if self.ca_expires <= now + Duration::minutes(5) {
            return Err(500);
        }
        let mut serial = [0; 20];
        SystemRandom::new().fill(&mut serial).map_err(|_| 500u16)?;
        serial[0] &= 0x7f;
        csr.params = CertificateParams::default();
        csr.params.distinguished_name = dn;
        csr.params.not_before = now - Duration::minutes(5);
        csr.params.not_after = (now + Duration::days(30)).min(self.ca_expires);
        csr.params.serial_number = Some(serial.to_vec().into());
        csr.params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        csr.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let certificate = csr.signed_by(&self.issuer).map_err(|_| 500u16)?;
        let id = device::identity(certificate.der());
        let not_after = device::certificate_not_after(certificate.der());
        tx.execute("INSERT INTO devices(id,enabled) VALUES (?1,1)", [&id])
            .map_err(|_| 500u16)?;
        if let Some(ts) = not_after {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS device_certificates (device TEXT PRIMARY KEY REFERENCES devices(id), not_after INTEGER NOT NULL);",
            )
            .map_err(|_| 500u16)?;
            tx.execute(
                "INSERT INTO device_certificates(device, not_after) VALUES (?1, ?2) ON CONFLICT(device) DO UPDATE SET not_after = excluded.not_after",
                params![&id, ts],
            )
            .map_err(|_| 500u16)?;
        }
        if let Some((dn, grants)) = directory_grant {
            directory::assign_enrolled(&tx, &id, &dn, grants).map_err(|_| 500u16)?;
        } else {
            let existing_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM enrolled_certificates WHERE scope = ?1",
                    [name],
                    |r| r.get(0),
                )
                .map_err(|_| 500u16)?;
            if existing_count == 0 {
                let has_scope_channels: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='enrollment_scope_channels')",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|_| 500u16)?;
                if has_scope_channels {
                    tx.execute(
                        "INSERT INTO memberships(channel,device,send,receive)
                         SELECT sc.channel,?1,sc.send,sc.receive FROM enrollment_scope_channels sc
                         JOIN channels c ON c.name=sc.channel
                         WHERE sc.scope=?2",
                        params![id, name],
                    )
                    .map_err(|_| 500u16)?;
                }
            } else {
                // Local renewal inherits only grants shared by all leaves in the scope.
                tx.execute("INSERT INTO memberships(channel,device,send,receive)
                SELECT m.channel,?1,min(m.send),min(m.receive) FROM memberships m
                JOIN enrolled_certificates c ON c.id=m.device WHERE c.scope=?2
                GROUP BY m.channel HAVING count(*)=(SELECT count(*) FROM enrolled_certificates WHERE scope=?2)", params![id, name]).map_err(|_| 500u16)?;
            }
        }
        tx.execute(
            "INSERT INTO enrolled_certificates(id,scope) VALUES (?1,?2)",
            params![id, name],
        )
        .map_err(|_| 500u16)?;
        tx.commit().map_err(|_| 500u16)?;
        crate::audit::record("enrollment", "issued", Some(&id), None);
        Ok(STANDARD.encode(certificate.der()))
    }
}
