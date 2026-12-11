//! Durable directional routing policy, keyed only by certificate identity.
use crate::device::Store;
use rusqlite::params;
use std::{io, path::Path};

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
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
        for id in [sender, recipient] {
            match crate::directory::authorize(self, id) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
                other => other?,
            }
        }
        self.connect(false)?
            .query_row(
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
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(error(
            "channel name must be 1-64 ASCII letters, digits, dots, underscores or hyphens",
        ));
    }
    let mut db = store.connect(true)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(error)?;
    match (args[0].as_str(), args.len()) {
        ("create", 5) => {
            tx.execute(
                "INSERT INTO channels(name) VALUES (?1) ON CONFLICT DO NOTHING",
                [name],
            )
            .map_err(error)?;
            tx.commit().map_err(error)?;
            crate::audit::record(
                "channel_create",
                "committed",
                Some(&crate::device::identity(name.as_bytes())),
                None,
            );
        }
        ("set", 9) if args[5] == "--id" && args[7] == "--mode" => {
            let id = &args[6];
            let (send, receive) = match args[8].as_str() {
                "send" => (true, false),
                "receive" => (false, true),
                "both" => (true, true),
                "none" => (false, false),
                _ => return Err(error(usage)),
            };
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND (enabled = 1 OR ?2)) AND EXISTS(SELECT 1 FROM channels WHERE name = ?3)", params![id, !send && !receive, name], |r| r.get(0)).map_err(error)?;
            if !exists {
                return Err(error("unknown channel or absent/disabled device"));
            }
            if crate::enrollment::is_directory_enrolled(&tx, id).map_err(error)? {
                return Err(error(
                    "channel membership is managed by directory enrollment",
                ));
            }
            if send || receive {
                tx.execute("INSERT INTO memberships(channel, device, send, receive) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(channel, device) DO UPDATE SET send = excluded.send, receive = excluded.receive", params![name, id, send, receive]).map_err(error)?;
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
                tx.execute("DELETE FROM memberships WHERE channel=?1 AND device<>?2 AND device IN (SELECT id FROM enrolled_certificates WHERE scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2))", params![name, id]).map_err(error)?;
                if send || receive {
                    tx.execute("INSERT INTO memberships(channel,device,send,receive) SELECT ?1,id,?3,?4 FROM enrolled_certificates WHERE id<>?2 AND scope IN (SELECT scope FROM enrolled_certificates WHERE id=?2)", params![name, id, send, receive]).map_err(error)?;
                }
            }
            tx.commit().map_err(error)?;
            crate::audit::record(
                "channel_membership",
                match (send, receive) {
                    (true, true) => "both",
                    (true, false) => "send",
                    (false, true) => "receive",
                    _ => "removed",
                },
                Some(id),
                None,
            );
        }
        _ => return Err(error(usage)),
    }
    Ok(())
}
