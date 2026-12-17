# Local device authorization

For [enrolled identities](enrollment.md), disabling any original or renewed
fingerprint also disables its enrollment scope and every associated leaf.
This prevents renewal from bypassing an operator's disable decision.

RT-08 adds a local SQLite store keyed by the SHA-256 digest of the verified leaf certificate DER. A CoT UID remains event data: two certificates using the same UID are separate devices. The database contains certificate fingerprints and enabled flags, not private keys. Protect its parent directory with operator-only filesystem permissions and keep it outside the checkout.

Build with `cargo build --locked`. Operator commands use the same executable:

```sh
target/debug/rusty-tak device init --store /private/operator/devices.sqlite
target/debug/rusty-tak device create --store /private/operator/devices.sqlite --cert /private/operator/device-a.pem
target/debug/rusty-tak device list --store /private/operator/devices.sqlite
target/debug/rusty-tak device disable --store /private/operator/devices.sqlite --id FINGERPRINT_FROM_CREATE_OR_LIST
```

`create` takes exactly one PEM leaf certificate and prints its lowercase SHA-256 fingerprint. The certificate still needs to pass the listener's client CA, validity and client-authentication checks. Creating an authorization does not issue a certificate or expand CA trust. `list` prints one `fingerprint enabled|disabled` row per device, ordered by fingerprint. Unknown devices are denied. Repeated `init`, `create` and `disable` are idempotent; creating a previously disabled certificate leaves it disabled. Re-enabling is intentionally not exposed in this milestone; authorize a replacement certificate. Disabling an unknown fingerprint fails without changing other rows.

SQLite commits each administrative mutation atomically and serializes concurrent writers. Failed mutations return nonzero. The schema uses `PRAGMA user_version = 2`; `device init` explicitly migrates version 1 without granting channel access (see [channel policy](channels.md)); unsupported versions fail closed rather than being overwritten. Only explicit `device init` can initialize a new store. Listener startup, create, disable and list do not create missing stores.

## Migrate from bootstrap trust

1. Keep the existing server certificate, key and client CA bundle. Inventory the individual client leaf certificates that should retain access; a CA bundle cannot identify which individual devices the operator intends to authorize.
2. Initialize a store outside the repository and run `device create` for each approved leaf. Check `device list` and configure explicit [channel membership](channels.md) before switching the listener.
3. Stop the bootstrap listener and restart with its existing arguments plus `--device-store /private/operator/devices.sqlite`:

   ```sh
   target/debug/rusty-tak --bind 127.0.0.1:8089 --cert /private/operator/server.pem --key /private/operator/server-key.pem --client-ca /private/operator/client-ca.pem --device-store /private/operator/devices.sqlite
   ```

4. Connect each approved client, then verify an unlisted CA-valid client is closed before event handling. Device entries survive subsequent restarts.

Omitting `--device-store` explicitly retains the RT-01 bootstrap mode, accepting any otherwise valid certificate under the configured client CA bundle. Removing that option rolls back to bootstrap trust and therefore removes the device allowlist and its disable enforcement. A missing or invalid configured store never triggers automatic fallback.

## Session behavior and limits

The managed listener checks authorization after TLS authentication and before every event handler call. A watcher checks each connected device every 100 ms and shuts down its socket when authorization is disabled or the store cannot be read, including idle sessions and incomplete frames. The store uses SQLite WAL mode so concurrent reads do not block on grant commits; reads wait up to two seconds for SQLite locks and writes wait up to five seconds. Disable success means the durable change committed; socket closure follows asynchronously on the watcher check, subject to scheduling and filesystem latency. An event already admitted to its handler may finish. Other devices remain connected.

The existing ten-second socket inactivity timeout still applies. Each managed session adds one watcher thread and short-lived database reads; session limits and large-scale performance remain RT-03 work. Device policy runs after the TLS handshake, so a denied certificate can complete TLS but cannot submit an accepted CoT event. This is local scripted evidence, not Android, iOS or Windows TAK qualification. See [RT-08 verification](evidence/rt-08-device-access.md).
