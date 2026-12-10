//! Scoped enrollment credentials and atomic certificate authorization.
use crate::{
    device::{self, Store},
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
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{io, num::NonZeroU32, path::Path};
use time::{Duration, OffsetDateTime};

fn error(_: impl std::fmt::Display) -> io::Error {
    io::Error::other("enrollment operation failed")
}
fn valid(value: &str) -> bool {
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
fn initialize(store: &Store) -> io::Result<()> {
    store.connect(true)?.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS enrollment_scopes (name TEXT PRIMARY KEY, uid TEXT NOT NULL UNIQUE, salt BLOB NOT NULL, verifier BLOB NOT NULL, expires INTEGER NOT NULL, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
        CREATE TABLE IF NOT EXISTS enrolled_certificates (id TEXT PRIMARY KEY, scope TEXT NOT NULL REFERENCES enrollment_scopes(name));
        COMMIT;").map_err(error)
}

pub fn command(args: &[String]) -> io::Result<()> {
    let usage = || {
        io::Error::other(
            "Usage: enrollment grant --store PATH --name NAME --uid UID --secret-file PATH; enrollment disable --store PATH --name NAME",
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
            store.connect(true)?.execute("INSERT INTO enrollment_scopes(name,uid,salt,verifier,expires,enabled) VALUES (?1,?2,?3,?4,?5,1)", params![args[4], args[6], salt, verifier, (OffsetDateTime::now_utc() + Duration::days(90)).unix_timestamp()]).map_err(error)?;
        }
        "disable" if args.len() == 5 => {
            let mut db = store.connect(true)?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(error)?;
            if tx
                .execute(
                    "UPDATE enrollment_scopes SET enabled=0 WHERE name=?1",
                    [&args[4]],
                )
                .map_err(error)?
                == 0
            {
                return Err(io::Error::other("unknown enrollment scope"));
            }
            tx.execute("UPDATE devices SET enabled=0 WHERE id IN (SELECT id FROM enrolled_certificates WHERE scope=?1)", [&args[4]]).map_err(error)?;
            tx.commit().map_err(error)?;
        }
        _ => return Err(usage()),
    }
    crate::audit::record(
        "enrollment_scope",
        if args[0] == "grant" {
            "granted"
        } else {
            "disabled"
        },
        Some(&device::identity(args[4].as_bytes())),
        None,
    );
    Ok(())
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
        if !valid(name) || secret.len() != 64 {
            return Err(401);
        }
        let mut db = self.store.connect(true).map_err(|_| 500u16)?;
        // Serialize issuance against disable: no new enabled fingerprint can escape a disable.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| 500u16)?;
        type Scope = (String, Vec<u8>, Vec<u8>, i64, bool);
        let scope: Option<Scope> = tx
            .query_row(
                "SELECT uid,salt,verifier,expires,enabled FROM enrollment_scopes WHERE name=?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|_| 500u16)?;
        let (uid, salt, verifier, expires, enabled) = scope.ok_or(401u16)?;
        if !enabled
            || expires <= OffsetDateTime::now_utc().unix_timestamp()
            || pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                iterations(),
                &salt,
                secret.as_bytes(),
                &verifier,
            )
            .is_err()
        {
            return Err(401);
        }
        let mut requested_uid = None;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').ok_or(400u16)?;
            if matches!(key, "clientUid" | "clientUID") && requested_uid.replace(value).is_some() {
                return Err(400);
            }
        }
        if requested_uid != Some(uid.as_str()) {
            return Err(403);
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
        tx.execute("INSERT INTO devices(id,enabled) VALUES (?1,1)", [&id])
            .map_err(|_| 500u16)?;
        // First enrollment has no grants. Renewal inherits only grants shared by
        // every existing leaf in the scope; inconsistent state fails restrictive.
        tx.execute("INSERT INTO memberships(channel,device,send,receive)
            SELECT m.channel,?1,min(m.send),min(m.receive) FROM memberships m
            JOIN enrolled_certificates c ON c.id=m.device WHERE c.scope=?2
            GROUP BY m.channel HAVING count(*)=(SELECT count(*) FROM enrolled_certificates WHERE scope=?2)", params![id, name]).map_err(|_| 500u16)?;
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
