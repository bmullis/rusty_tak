//! Durable directional routing policy, keyed only by certificate identity.
use crate::device::Store;
use rusqlite::params;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
    path::Path,
};

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(crate) struct ViewerGrants {
    pub(crate) grants: HashMap<String, (bool, bool)>,
    pub(crate) send_channels: Vec<String>,
}

impl Store {
    /// A single database snapshot checks both device states and a common channel.
    pub fn can_relay(&self, sender: &str, recipient: &str) -> io::Result<bool> {
        self.can_relay_on(sender, recipient, None)
    }

    /// Restrict a relay to one channel when crossing a federation boundary.
    pub fn can_relay_on(
        &self,
        sender: &str,
        recipient: &str,
        channel: Option<&str>,
    ) -> io::Result<bool> {
        let db = self.connect(false)?;
        for id in [sender, recipient] {
            match crate::directory::authorize_on(self, &db, id) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
                other => other?,
            }
        }
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memberships s
             JOIN memberships r ON r.channel = s.channel
             JOIN channels c ON c.name = s.channel
             JOIN devices sd ON sd.id = s.device
             JOIN devices rd ON rd.id = r.device
             WHERE s.device = ?1 AND r.device = ?2 AND s.send = 1
             AND r.receive = 1 AND sd.enabled = 1 AND rd.enabled = 1
             AND (?3 IS NULL OR c.name = ?3))",
            params![sender, recipient, channel],
            |r| r.get(0),
        )
        .map_err(error)
    }
    /// Current `(send, receive)` grant of one admitted device on one channel.
    /// A disabled, absent or directory-denied device holds neither.
    pub(crate) fn channel_grant(&self, id: &str, channel: &str) -> io::Result<(bool, bool)> {
        let db = self.connect(false)?;
        match self.authorize_on(&db, id) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok((false, false)),
            other => other?,
        }
        db.query_row(
            "SELECT COALESCE(MAX(m.send), 0), COALESCE(MAX(m.receive), 0) FROM memberships m
             JOIN devices d ON d.id = m.device JOIN channels c ON c.name = m.channel
             WHERE m.device = ?1 AND m.channel = ?2 AND d.enabled = 1",
            params![id, channel],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(error)
    }

    /// Check in one snapshot whether `sender` is registered, enabled, directory-admitted,
    /// and holds a `send` grant on at least one configured channel.
    pub(crate) fn can_send_any_channel(&self, sender: &str) -> io::Result<bool> {
        let db = self.connect(false)?;
        match self.authorize_on(&db, sender) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
            other => other?,
        }
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memberships m
             JOIN channels c ON c.name = m.channel
             JOIN devices d ON d.id = m.device
             WHERE m.device = ?1 AND m.send = 1 AND d.enabled = 1)",
            params![sender],
            |r| r.get(0),
        )
        .map_err(error)
    }

    /// Current channel grants and ordered send channels for one viewer in a single read.
    pub(crate) fn viewer_grants(&self, id: &str) -> io::Result<ViewerGrants> {
        let db = self.connect(false)?;
        match self.authorize_on(&db, id) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(ViewerGrants {
                    grants: HashMap::new(),
                    send_channels: Vec::new(),
                });
            }
            other => other?,
        }
        let mut query = db
            .prepare(
                "SELECT m.channel, m.send, m.receive FROM memberships m
             JOIN devices d ON d.id = m.device JOIN channels c ON c.name = m.channel
             WHERE m.device = ?1 AND d.enabled = 1 ORDER BY m.channel",
            )
            .map_err(error)?;
        let rows = query
            .query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })
            .map_err(error)?;
        let mut grants = HashMap::new();
        let mut send_channels = Vec::new();
        for row in rows {
            let (channel, send, receive) = row.map_err(error)?;
            if send && send_channels.len() < 128 {
                send_channels.push(channel.clone());
            }
            grants.insert(channel, (send, receive));
        }
        Ok(ViewerGrants {
            grants,
            send_channels,
        })
    }

    /// Record the channels authorized at publication so old map data cannot
    /// move into a newly granted channel.
    pub(crate) fn publication_channels(&self, sender: &str) -> io::Result<BTreeSet<String>> {
        let db = self.connect(false)?;
        self.authorize_on(&db, sender)?;
        let mut query = db
            .prepare(
                "SELECT m.channel FROM memberships m JOIN devices d ON d.id=m.device
             WHERE m.device=?1 AND m.send=1 AND d.enabled=1 LIMIT 129",
            )
            .map_err(error)?;
        let channels = query
            .query_map([sender], |row| row.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .map_err(error)?;
        if channels.len() > 128 {
            Ok(BTreeSet::new())
        } else {
            Ok(channels)
        }
    }

    /// Current directional grants from one SQLite snapshot, followed by the
    /// same directory lease check used by the managed relay.
    pub(crate) fn map_publishers(
        &self,
        recipient: &str,
        publishers: &HashSet<&str>,
    ) -> io::Result<HashMap<String, BTreeSet<String>>> {
        let db = self.connect(false)?;
        let mut query = db
            .prepare(
                "SELECT s.device, s.channel FROM memberships r
             JOIN memberships s ON s.channel=r.channel
             JOIN devices sd ON sd.id=s.device
             JOIN devices rd ON rd.id=r.device
             WHERE r.device=?1 AND r.receive=1 AND s.send=1
             AND sd.enabled=1 AND rd.enabled=1",
            )
            .map_err(error)?;
        let rows = query
            .query_map([recipient], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(error)?;
        let mut result = HashMap::<String, BTreeSet<String>>::new();
        for row in rows {
            let (sender, channel) = row.map_err(error)?;
            if publishers.contains(sender.as_str()) {
                result.entry(sender).or_default().insert(channel);
            }
        }
        let mut denied = Vec::new();
        for sender in result.keys() {
            match crate::directory::authorize_on(self, &db, sender) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    denied.push(sender.clone())
                }
                other => other?,
            }
        }
        for sender in denied {
            result.remove(&sender);
        }
        Ok(result)
    }
}

pub(crate) fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "channel name must be 1-64 ASCII letters, digits, dots, underscores or hyphens",
        ));
    }
    Ok(())
}

/// Atomically create a channel. Returns `Ok(true)` if inserted, `Ok(false)` if it already existed.
pub(crate) fn create(store: &Store, name: &str) -> io::Result<bool> {
    validate_name(name)?;
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    let changed = tx
        .execute(
            "INSERT INTO channels(name) VALUES (?1) ON CONFLICT DO NOTHING",
            [name],
        )
        .map_err(error)?;
    tx.commit().map_err(error)?;
    if changed > 0 {
        crate::audit::record(
            "channel_create",
            "committed",
            Some(&crate::device::identity(name.as_bytes())),
            None,
        );
    }
    Ok(changed > 0)
}

/// Atomically replace a device's directional membership on one channel and synchronize
/// sibling leaves in the same local enrollment scope.
pub(crate) fn set(store: &Store, name: &str, id: &str, mode: &str) -> io::Result<&'static str> {
    validate_name(name)?;
    let (send, receive) = match mode {
        "send" => (true, false),
        "receive" => (false, true),
        "both" => (true, true),
        "none" => (false, false),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "mode must be send, receive, both, or none",
            ));
        }
    };
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND (enabled = 1 OR ?2)) AND EXISTS(SELECT 1 FROM channels WHERE name = ?3)",
            params![id, !send && !receive, name],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !exists {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown channel or absent/disabled device",
        ));
    }
    if crate::enrollment::is_directory_enrolled(&tx, id).map_err(error)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "channel membership is managed by directory enrollment",
        ));
    }
    if send || receive {
        tx.execute(
            "INSERT INTO memberships(channel, device, send, receive) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(channel, device) DO UPDATE SET send = excluded.send, receive = excluded.receive",
            params![name, id, send, receive],
        )
        .map_err(error)?;
    } else {
        tx.execute(
            "DELETE FROM memberships WHERE channel = ?1 AND device = ?2",
            params![name, id],
        )
        .map_err(error)?;
    }
    // Renewed certificates represent the same enrollment scope. Keep
    // explicit operator policy consistent across all of its leaves.
    let enrollment: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='enrollment_scopes')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    if enrollment {
        tx.execute(
            "DELETE FROM memberships WHERE channel=?1 AND device<>?2 AND device IN (SELECT id FROM enrolled_certificates WHERE scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2))",
            params![name, id],
        )
        .map_err(error)?;
        if send || receive {
            tx.execute(
                "INSERT INTO memberships(channel,device,send,receive) SELECT ?1,id,?3,?4 FROM enrolled_certificates WHERE id<>?2 AND scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2)",
                params![name, id, send, receive],
            )
            .map_err(error)?;
        }
    }
    tx.commit().map_err(error)?;
    let outcome = match (send, receive) {
        (true, true) => "both",
        (true, false) => "send",
        (false, true) => "receive",
        _ => "removed",
    };
    crate::audit::record("channel_membership", outcome, Some(id), None);
    Ok(outcome)
}

/// Atomically set or remove directional membership on one channel for a batch
/// of devices (`1..=200`) in a single SQLite `Immediate` transaction. Validates
/// the channel and every targeted device before mutating anything; rolls back
/// completely if any device is unknown, disabled (for non-`none` grants), or
/// directory-enrolled.
pub(crate) fn bulk_set(
    store: &Store,
    name: &str,
    ids: &[String],
    mode: &str,
) -> io::Result<(&'static str, Vec<String>)> {
    validate_name(name)?;
    let (send, receive) = match mode {
        "send" => (true, false),
        "receive" => (false, true),
        "both" => (true, true),
        "none" => (false, false),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "access must be send, receive, both, or none",
            ));
        }
    };
    if ids.is_empty() || ids.len() > 200 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "provide between 1 and 200 device identities",
        ));
    }
    let mut unique = Vec::with_capacity(ids.len());
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        if !crate::device::valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid device identity",
            ));
        }
        if seen.insert(id.as_str()) {
            unique.push(id.clone());
        }
    }
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    let channel_exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )
        .map_err(error)?;
    if !channel_exists {
        return Err(io::Error::new(io::ErrorKind::NotFound, "unknown channel"));
    }
    for id in &unique {
        let device_ok: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND (enabled = 1 OR ?2))",
                params![id, !send && !receive],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !device_ok {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown or disabled device identity",
            ));
        }
        if crate::enrollment::is_directory_enrolled(&tx, id).map_err(error)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "channel membership is managed by directory enrollment",
            ));
        }
    }
    let enrollment: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='enrollment_scopes')",
            [],
            |r| r.get(0),
        )
        .map_err(error)?;
    for id in &unique {
        if send || receive {
            tx.execute(
                "INSERT INTO memberships(channel, device, send, receive) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(channel, device) DO UPDATE SET send = excluded.send, receive = excluded.receive",
                params![name, id, send, receive],
            )
            .map_err(error)?;
        } else {
            tx.execute(
                "DELETE FROM memberships WHERE channel = ?1 AND device = ?2",
                params![name, id],
            )
            .map_err(error)?;
        }
        if enrollment {
            tx.execute(
                "DELETE FROM memberships WHERE channel=?1 AND device<>?2 AND device IN (SELECT id FROM enrolled_certificates WHERE scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2))",
                params![name, id],
            )
            .map_err(error)?;
            if send || receive {
                tx.execute(
                    "INSERT INTO memberships(channel,device,send,receive) SELECT ?1,id,?3,?4 FROM enrolled_certificates WHERE id<>?2 AND scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2)",
                    params![name, id, send, receive],
                )
                .map_err(error)?;
            }
        }
    }
    tx.commit().map_err(error)?;
    let outcome = match (send, receive) {
        (true, true) => "both",
        (true, false) => "send",
        (false, true) => "receive",
        _ => "removed",
    };
    Ok((outcome, unique))
}

/// Operator-only local commands. Set replaces both directions atomically.
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: channel list --store PATH; channel create --store PATH --name NAME; channel set --store PATH --name NAME --id SHA256 --mode send|receive|both|none";
    if args.len() < 3 || args[1] != "--store" {
        return Err(error(usage));
    }
    let store = Store::open(Path::new(&args[2]))?;
    if args[0] == "list" && args.len() == 3 {
        let db = store.connect(false)?;
        let mut query = db.prepare("SELECT c.name, COALESCE(m.device, '-'), COALESCE(m.send, 0), COALESCE(m.receive, 0) FROM channels c LEFT JOIN memberships m ON m.channel = c.name ORDER BY c.name, m.device").map_err(error)?;
        for row in query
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
            let (name, id, send, receive) = row.map_err(error)?;
            println!("{name} {id} send={send} receive={receive}");
        }
        return Ok(());
    }
    if args.len() < 5 || args[3] != "--name" {
        return Err(error(usage));
    }
    let name = &args[4];
    validate_name(name)?;
    match (args[0].as_str(), args.len()) {
        ("create", 5) => {
            create(&store, name)?;
        }
        ("set", 9) if args[5] == "--id" && args[7] == "--mode" => {
            let mode = args[8].as_str();
            if !matches!(mode, "send" | "receive" | "both" | "none") {
                return Err(error(usage));
            }
            set(&store, name, &args[6], mode)?;
        }
        _ => return Err(error(usage)),
    }
    Ok(())
}
