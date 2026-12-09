# Local directional channels

With `--device-store`, each event can reach another session only when its authenticated certificate has send permission on a named channel and the recipient's certificate has receive permission on the same channel. Both devices must still be enabled. Events retain their original bytes; the CoT UID and detail elements never select or expand permissions. Membership in multiple common channels still produces one delivery per recipient session.

For [enrolled certificates](enrollment.md), an explicit channel change on any
leaf applies atomically to every leaf in its enrollment scope. Renewal preserves
those grants; first enrollment grants no channel access. Removing a grant also
removes it from older leaves so renewal cannot recover stale permissions.

Initialize or migrate the existing device store with the listener stopped, then provision explicit grants:

```sh
target/debug/rusty-tak device init --store /private/operator/devices.sqlite
target/debug/rusty-tak channel create --store /private/operator/devices.sqlite --name operations
target/debug/rusty-tak channel set --store /private/operator/devices.sqlite --name operations --id SENDER_FINGERPRINT --mode send
target/debug/rusty-tak channel set --store /private/operator/devices.sqlite --name operations --id RECEIVER_FINGERPRINT --mode receive
target/debug/rusty-tak channel list --store /private/operator/devices.sqlite
```

Use the fingerprints from `device create` or `device list`. `--mode both` grants both directions; `--mode none` removes the membership. Set replaces both directions atomically rather than accumulating grants. Channel names are case-sensitive, 1–64 ASCII letters, digits, dots, underscores or hyphens. List includes empty channels and all configured directions, ordered by channel and fingerprint. Create and repeated sets are idempotent. Unknown channels/devices, disabled grant targets and invalid modes fail without mutation; removing a disabled device's membership is allowed. Commands require local filesystem access to the operator-owned store, and use SQLite transactions and foreign keys.

Schema version 2 adds channels and memberships. Explicit `device init` migrates version 1 atomically, preserving device enabled/disabled state and granting no implicit channel access. Back up the stopped version 1 store before migration if rollback to the earlier binary is needed. Existing version 2 stores retain memberships on repeated init. Server startup rejects an unmigrated, missing or invalid store. Newly created devices have no channel grants. Enabled devices can connect and submit valid frames to the existing event handler without any memberships, but those frames cannot relay to peers.

Authorization is checked both before queueing a delivery and immediately before writing it, including the current sender and recipient enabled flags. Removing either direction stops subsequent relay, including queued frames whose final check has not run. A socket write already authorized or bytes already on the network cannot be recalled. Membership changes leave sessions connected; granting access takes effect on subsequent events. Duplicate sessions use the same certificate permissions; sender-only duplicates cannot receive, and recipient-only duplicates cannot send. Only the originating session is excluded from delivery. A disabled device still loses all its sessions through the existing watcher.

Omitting `--device-store` retains the existing CA-only bootstrap relay, with no channel policy. This is an explicit configuration mode, never a fallback when storage fails. Database read failures fail closed. The existing connection, framing, queue and socket limits still apply; each managed relay now performs SQLite policy reads per candidate recipient and outbound write. Large-scale performance and actual TAK application map behavior are not established by the local scripted tests. [RT-10 evidence](evidence/rt-10-channel-membership.md) records the tested paths.
