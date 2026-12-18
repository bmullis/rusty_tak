//! Local LDAP authentication bridge. Directory certificates have a 60-second lease.
//! Local operator selection binds the certificate to a DN; CoT never supplies identity.
use crate::device::Store;
use ldap3::{LdapConn, LdapConnSettings, Scope, SearchEntry};
use rusqlite::{OptionalExtension, Transaction, params};
use std::{collections::HashMap, fs, io, path::Path, sync::Arc, time::Duration};

const DEFAULT_USER_FILTER: &str = "(&(objectClass=inetOrgPerson)(employeeType=active))";
const LEASE_SECS: u64 = 60;
const AD_ACCOUNT_DISABLE: u32 = 0x0002;
const AD_LOCKOUT: u32 = 0x0010;

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "directory access denied")
}
fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(crate) fn authorize(store: &Store, id: &str) -> io::Result<()> {
    let db = store.connect(false)?;
    authorize_on(store, &db, id)
}

pub(crate) fn authorize_on(store: &Store, db: &rusqlite::Connection, id: &str) -> io::Result<()> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='directory_leases')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if exists {
        let valid: Option<bool> = db
            .query_row(
                "SELECT expires > unixepoch() FROM directory_leases WHERE device=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(error)?;
        if valid == Some(false)
            || (valid.is_some()
                && store.directory_config().is_none()
                && crate::enrollment::is_directory_enrolled(db, id).map_err(error)?)
        {
            return Err(denied());
        }
    }
    Ok(())
}

fn required<'a>(config: &'a serde_json::Value, key: &str) -> io::Result<&'a str> {
    config[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(format!("missing {key}")))
}

fn user_filter(config: &serde_json::Value) -> io::Result<&str> {
    match config.get("user_filter") {
        None | Some(serde_json::Value::Null) => Ok(DEFAULT_USER_FILTER),
        Some(value) => {
            let trimmed = value
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| error("invalid user_filter"))?;
            ldap3::parse_filter(trimmed).map_err(|()| error("invalid user_filter"))?;
            Ok(trimmed)
        }
    }
}

fn refresh_interval_from(config: &serde_json::Value) -> io::Result<Option<Duration>> {
    match config.get("refresh_interval_secs") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|secs| (1..=LEASE_SECS).contains(secs))
            .map(|secs| Some(Duration::from_secs(secs)))
            .ok_or_else(|| error("invalid refresh_interval_secs")),
    }
}

fn parse_config(config_path: &Path) -> io::Result<serde_json::Value> {
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(config_path)?).map_err(error)?;
    let _ = user_filter(&config)?;
    let _ = refresh_interval_from(&config)?;
    Ok(config)
}

pub(crate) fn refresh_interval(config_path: &Path) -> io::Result<Option<Duration>> {
    let config = parse_config(config_path)?;
    refresh_interval_from(&config)
}

pub(crate) fn has_lease(store: &Store, id: &str) -> io::Result<bool> {
    let db = store.connect(false)?;
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='directory_leases')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !exists {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM directory_leases WHERE device=?1)",
        [id],
        |r| r.get(0),
    )
    .map_err(error)
}

fn base_attr_name(name: &str) -> &str {
    name.split(';').next().unwrap_or(name)
}

fn uac_value_enabled(raw: &str) -> bool {
    match raw.trim().parse::<u32>() {
        Ok(bits) => (bits & (AD_ACCOUNT_DISABLE | AD_LOCKOUT)) == 0,
        Err(_) => false,
    }
}

/// Fail closed on OpenLDAP ppolicy locks (`pwdAccountLockedTime`) and Active
/// Directory `userAccountControl` disabled/locked bits (`ACCOUNTDISABLE`/`LOCKOUT`),
/// inspecting both text and binary attributes and stripping RFC 4512 options.
fn account_enabled(
    attrs: &HashMap<String, Vec<String>>,
    bin_attrs: &HashMap<String, Vec<Vec<u8>>>,
) -> bool {
    for (key, values) in attrs {
        let base = base_attr_name(key);
        if base.eq_ignore_ascii_case("pwdAccountLockedTime") && !values.is_empty() {
            return false;
        }
        if base.eq_ignore_ascii_case("userAccountControl")
            && (values.is_empty() || !values.iter().all(|v| uac_value_enabled(v)))
        {
            return false;
        }
    }
    for (key, values) in bin_attrs {
        let base = base_attr_name(key);
        if base.eq_ignore_ascii_case("pwdAccountLockedTime") && !values.is_empty() {
            return false;
        }
        if base.eq_ignore_ascii_case("userAccountControl") {
            if values.is_empty() {
                return false;
            }
            for raw in values {
                let Ok(text) = std::str::from_utf8(raw) else {
                    return false;
                };
                if !uac_value_enabled(text) {
                    return false;
                }
            }
        }
    }
    true
}

/// LDAP operations are bounded and use a private CA plus hostname verification.
fn connect(config: &serde_json::Value) -> io::Result<LdapConn> {
    let url = required(config, "url")?;
    if !url.starts_with("ldaps://") {
        return Err(error("directory requires ldaps://"));
    }
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut io::BufReader::new(fs::File::open(required(
        config, "ca",
    )?)?)) {
        roots.add(cert?).map_err(error)?;
    }
    let tls = rustls::ClientConfig::builder_with_provider(crate::listener::crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(error)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    LdapConn::with_settings(
        LdapConnSettings::new()
            .set_conn_timeout(Duration::from_secs(3))
            .set_config(Arc::new(tls)),
        url,
    )
    .map_err(|_| error("directory TLS connection failed"))
}

fn bind(ldap: &mut LdapConn, dn: &str, password: &str) -> io::Result<()> {
    // LDAP empty-password binds can succeed anonymously. Never accept one.
    if dn.is_empty() || password.is_empty() {
        return Err(denied());
    }
    ldap.with_timeout(Duration::from_secs(3))
        .simple_bind(dn, password)
        .and_then(|r| r.success())
        .map_err(|_| denied())?;
    Ok(())
}

pub(crate) fn authenticate(
    config_path: &Path,
    dn: &str,
    password: &str,
) -> io::Result<Vec<(String, bool, bool)>> {
    let config = parse_config(config_path)?;
    let mut ldap = connect(&config)?;
    bind(&mut ldap, dn, password)?;
    lookup(&mut ldap, &config, dn)
}

fn initialize(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS directory_leases(device TEXT PRIMARY KEY REFERENCES devices(id), dn TEXT NOT NULL, expires INTEGER NOT NULL, generation INTEGER NOT NULL)")
}

pub(crate) fn assign_enrolled(
    tx: &Transaction<'_>,
    id: &str,
    dn: &str,
    grants: Vec<(String, bool, bool)>,
) -> rusqlite::Result<()> {
    initialize(tx)?;
    tx.execute(
        "INSERT INTO directory_leases VALUES (?1,?2,unixepoch()+60,1)",
        params![id, dn],
    )?;
    insert_grants(tx, id, grants)
}

fn insert_grants(
    tx: &Transaction<'_>,
    id: &str,
    grants: Vec<(String, bool, bool)>,
) -> rusqlite::Result<()> {
    for (channel, send, receive) in grants {
        tx.execute("INSERT INTO memberships(channel,device,send,receive) VALUES (?1,?2,?3,?4) ON CONFLICT(channel,device) DO UPDATE SET send=MAX(send,excluded.send),receive=MAX(receive,excluded.receive)", params![channel,id,send,receive])?;
    }
    Ok(())
}

fn lookup(
    ldap: &mut LdapConn,
    config: &serde_json::Value,
    dn: &str,
) -> io::Result<Vec<(String, bool, bool)>> {
    let _ = refresh_interval_from(config)?;
    let filter = user_filter(config)?;
    let service_password = fs::read_to_string(required(config, "service_password_file")?)?;
    bind(
        ldap,
        required(config, "service_dn")?,
        service_password.trim_end_matches(['\r', '\n']),
    )?;
    // Check both the configured user filter (defaulting to inetOrgPerson +
    // active marker) and native OpenLDAP ppolicy / AD lock/disable attributes.
    let (users, _) = ldap
        .with_timeout(Duration::from_secs(3))
        .search(
            dn,
            Scope::Base,
            filter,
            vec!["pwdAccountLockedTime", "userAccountControl"],
        )
        .and_then(|r| r.success())
        .map_err(|_| denied())?;
    if users.len() != 1 {
        return Err(denied());
    }
    let user_entry = SearchEntry::construct(users.into_iter().next().unwrap());
    if !account_enabled(&user_entry.attrs, &user_entry.bin_attrs) {
        return Err(denied());
    }
    let filter = format!(
        "(&(objectClass=groupOfNames)(member={}))",
        ldap3::ldap_escape(dn)
    );
    let (groups, _) = ldap
        .with_timeout(Duration::from_secs(3))
        .search(
            required(config, "group_base")?,
            Scope::Subtree,
            &filter,
            vec!["cn"],
        )
        .and_then(|r| r.success())
        .map_err(|_| denied())?;
    let mapping = config["groups"]
        .as_object()
        .ok_or_else(|| error("missing group mapping"))?;
    let mut grants = Vec::new();
    for group in groups {
        let entry = SearchEntry::construct(group);
        if let Some(rule) = mapping.get(&entry.dn) {
            let channel = required(rule, "channel")?.to_owned();
            let (send, receive) = match required(rule, "mode")? {
                "send" => (true, false),
                "receive" => (false, true),
                "both" => (true, true),
                _ => return Err(error("invalid group mode")),
            };
            grants.push((channel, send, receive));
        }
    }
    if grants.is_empty() {
        return Err(denied());
    }
    Ok(grants)
}

/// Recheck a previously authenticated certificate association. Never extends its
/// password-authenticated lease. Network I/O occurs outside the write lock.
pub(crate) fn admit(store: &Store, id: &str, config_path: &Path) -> io::Result<()> {
    let mut db = store.connect(true)?;
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='directory_leases')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !exists {
        return Ok(());
    }
    let lease: Option<(String, i64)> = db
        .query_row(
            "SELECT dn,generation FROM directory_leases WHERE device=?1 AND expires>unixepoch()",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(error)?;
    let Some((dn, generation)) = lease else {
        return authorize(store, id);
    };
    let result = (|| {
        let config = parse_config(config_path)?;
        lookup(&mut connect(&config)?, &config, &dn)
    })();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    let current: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM directory_leases l JOIN devices d ON d.id=l.device WHERE l.device=?1 AND generation=?2 AND expires>unixepoch() AND d.enabled=1)", params![id,generation], |r| r.get(0)).map_err(error)?;
    if !current {
        return Err(denied());
    }
    let result = result.and_then(|grants| {
        for (channel, _, _) in &grants {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM channels WHERE name=?1)",
                    [channel],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if !exists {
                return Err(denied());
            }
        }
        Ok(grants)
    });
    // Serialize competing admissions too: an older successful lookup must not
    // resurrect state revoked or replaced by a newer completed admission.
    tx.execute(
        "UPDATE directory_leases SET generation=generation+1 WHERE device=?1",
        [id],
    )
    .map_err(error)?;
    tx.execute("DELETE FROM memberships WHERE device=?1", [id])
        .map_err(error)?;
    let granted = result.is_ok();
    if let Ok(grants) = result {
        insert_grants(&tx, id, grants).map_err(error)?;
    } else {
        tx.execute(
            "UPDATE directory_leases SET expires=0 WHERE device=?1",
            [id],
        )
        .map_err(error)?;
    }
    tx.commit().map_err(error)?;
    crate::audit::record(
        "directory_admission",
        if granted { "granted" } else { "denied" },
        Some(id),
        None,
    );
    if granted { Ok(()) } else { Err(denied()) }
}

/// Operator-only bridge, not an HTTP login or enrollment endpoint. Passwords are
/// read from files, never arguments; error messages omit LDAP diagnostic text.
pub fn command(args: &[String]) -> io::Result<()> {
    if args.len() != 10
        || args[0] != "--store"
        || args[2] != "--config"
        || args[4] != "--id"
        || args[6] != "--dn"
        || args[8] != "--password-file"
    {
        return Err(error(
            "Usage: directory --store PATH --config JSON --id SHA256 --dn DN --password-file PATH",
        ));
    }
    let store = Store::open(Path::new(&args[1]))?;
    let id = &args[5];
    let dn = &args[7];
    let mut db = store.connect(true)?;
    // Revoke before network/file I/O; a crash, bad config or outage cannot leave
    // the old grant behind. BEGIN IMMEDIATE serializes local policy mutation.
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    initialize(&tx).map_err(error)?;
    let enabled: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE id=?1 AND enabled=1)",
            [id],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !enabled {
        return Err(denied());
    }
    let old_dn: Option<String> = tx
        .query_row(
            "SELECT dn FROM directory_leases WHERE device=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(error)?;
    if old_dn.as_ref().is_some_and(|old| old != dn) {
        return Err(denied());
    }
    tx.execute("INSERT INTO directory_leases VALUES (?1,?2,0,1) ON CONFLICT(device) DO UPDATE SET expires=0,generation=generation+1", params![id,dn]).map_err(error)?;
    let generation: i64 = tx
        .query_row(
            "SELECT generation FROM directory_leases WHERE device=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(error)?;
    tx.execute("DELETE FROM memberships WHERE device=?1", [id])
        .map_err(error)?;
    tx.commit().map_err(error)?;
    let result = (|| {
        let password = fs::read_to_string(&args[9])?;
        let grants = authenticate(
            Path::new(&args[3]),
            dn,
            password.trim_end_matches(['\r', '\n']),
        )?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let changed = tx.execute("UPDATE directory_leases SET expires=unixepoch()+60 WHERE device=?1 AND generation=?2 AND EXISTS(SELECT 1 FROM devices WHERE id=?1 AND enabled=1)", params![id,generation]).map_err(error)?;
        if changed != 1 {
            return Err(denied());
        }
        tx.execute("DELETE FROM memberships WHERE device=?1", [id])
            .map_err(error)?;
        insert_grants(&tx, id, grants).map_err(error)?;
        tx.commit().map_err(error)
    })();
    crate::audit::record(
        "directory_auth",
        if result.is_ok() { "granted" } else { "denied" },
        Some(id),
        None,
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_enabled_denies_openldap_ppolicy_and_ad_disable_flags() {
        let empty = HashMap::new();
        let empty_bin = HashMap::new();
        assert!(account_enabled(&empty, &empty_bin));

        for (attr, values) in [
            ("pwdAccountLockedTime", vec!["000001010000Z".into()]),
            ("pwdaccountlockedtime", vec!["20261217120000Z".into()]),
            ("pwdAccountLockedTime", vec!["   ".into()]),
            ("pwdAccountLockedTime", vec![String::new()]),
            ("pwdAccountLockedTime;binary", vec!["000001010000Z".into()]),
            ("pwdAccountLockedTime;x-opt", vec![" ".into()]),
        ] {
            let mut attrs = HashMap::new();
            attrs.insert(attr.into(), values);
            assert!(!account_enabled(&attrs, &empty_bin), "attr={attr}");
        }

        let mut bin_locked = HashMap::new();
        bin_locked.insert(
            "pwdAccountLockedTime;binary".into(),
            vec![b"000001010000Z".to_vec()],
        );
        assert!(!account_enabled(&empty, &bin_locked));

        let mut ad_normal = HashMap::new();
        ad_normal.insert("userAccountControl".into(), vec!["512".into()]);
        assert!(account_enabled(&ad_normal, &empty_bin));

        let mut ad_normal_opt = HashMap::new();
        ad_normal_opt.insert("userAccountControl;x-opt".into(), vec![" 512 ".into()]);
        assert!(account_enabled(&ad_normal_opt, &empty_bin));

        let mut ad_bin_normal = HashMap::new();
        ad_bin_normal.insert("userAccountControl;binary".into(), vec![b"512".to_vec()]);
        assert!(account_enabled(&empty, &ad_bin_normal));

        for (attr, values) in [
            ("userAccountControl", vec!["514".into()]),
            ("userAccountControl", vec!["528".into()]),
            ("userAccountControl", vec!["not-a-number".into()]),
            ("userAccountControl", vec![String::new()]),
            ("userAccountControl", vec!["   ".into()]),
            ("userAccountControl", vec![]),
            ("userAccountControl;binary", vec!["514".into()]),
        ] {
            let mut attrs = HashMap::new();
            attrs.insert(attr.into(), values);
            assert!(!account_enabled(&attrs, &empty_bin), "attr={attr}");
        }

        for (attr, values) in [
            ("userAccountControl;binary", vec![b"514".to_vec()]),
            ("userAccountControl;binary", vec![vec![0xff, 0xfe]]),
            ("userAccountControl", vec![b"".to_vec()]),
            ("userAccountControl", vec![]),
        ] {
            let mut bin = HashMap::new();
            bin.insert(attr.into(), values);
            assert!(!account_enabled(&empty, &bin), "bin_attr={attr}");
        }
    }

    #[test]
    fn config_options_validate_user_filter_and_refresh_interval() {
        let base = serde_json::json!({});
        assert_eq!(user_filter(&base).unwrap(), DEFAULT_USER_FILTER);
        assert_eq!(refresh_interval_from(&base).unwrap(), None);

        let custom = serde_json::json!({
            "user_filter": " (objectClass=inetOrgPerson) ",
            "refresh_interval_secs": 5
        });
        assert_eq!(user_filter(&custom).unwrap(), "(objectClass=inetOrgPerson)");
        assert_eq!(
            refresh_interval_from(&custom).unwrap(),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            refresh_interval_from(&serde_json::json!({"refresh_interval_secs": 1})).unwrap(),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            refresh_interval_from(&serde_json::json!({"refresh_interval_secs": 60})).unwrap(),
            Some(Duration::from_secs(60))
        );

        for invalid in [
            serde_json::json!({"user_filter": ""}),
            serde_json::json!({"user_filter": "   "}),
            serde_json::json!({"user_filter": 123}),
            serde_json::json!({"user_filter": "not-a-filter"}),
            serde_json::json!({"user_filter": "(&(objectClass=inetOrgPerson)"}),
        ] {
            assert!(user_filter(&invalid).is_err(), "{invalid}");
        }

        for invalid in [
            serde_json::json!({"refresh_interval_secs": 0}),
            serde_json::json!({"refresh_interval_secs": 61}),
            serde_json::json!({"refresh_interval_secs": u64::MAX}),
            serde_json::json!({"refresh_interval_secs": -1}),
            serde_json::json!({"refresh_interval_secs": "5"}),
        ] {
            assert!(refresh_interval_from(&invalid).is_err(), "{invalid}");
        }
    }
}
