use std::{collections::HashMap, env, net::SocketAddr, path::Path, process::ExitCode};

const USAGE: &str = "Usage: rusty-tak --bind 127.0.0.1:8089 [--allow-non-loopback-bind] --cert SERVER.pem --key SERVER-key.pem --client-ca CLIENT-CA.pem [--device-store PATH] [--directory-admission cached | --directory-admission fresh --directory-config PATH] [--encoding xml|tak-v1] [--health-bind 127.0.0.1:8090] [--metrics-bind 127.0.0.1:9090] [--udp-ingest LOOPBACK:PORT --udp-ingest-identity SHA256] [--history-store PATH [--history-retention-hours HOURS]] [--video-store PATH] [--emergency-store PATH [--emergency-max-age-secs SECS]] [--geofence-store PATH] [--https-bind 127.0.0.1:8443 --enrollment-ca-key CA-key.pem [--profile-store PATH] [--missions enabled]] [--map-bind IP:8444 --map-assets DIST [--map-tiles URL | --map-basemap DIR | --map-mbtiles PATH] [--point-store PATH]] [--plugin-store PATH] [--package-store PATH --package-origin https://localhost:8443] (or: device init|create|disable|set-admin|list --store PATH; channel create|set|list --store PATH; history export|prune --store PATH ...; video init|list|add|remove --store PATH ...; package init --store PATH; profile ...; directory ...; mission init|bind --store PATH ...; point init|list --store PATH; enrollment grant|grant-directory|disable --store PATH --name NAME ...)";

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "plugin") {
        args.next();
        return rusty_tak::plugin::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "package") {
        args.next();
        let args = args.collect::<Vec<_>>();
        if args.len() != 3 || args[0] != "init" || args[1] != "--store" {
            return Err("Usage: package init --store PATH".into());
        }
        return rusty_tak::package::Store::init(Path::new(&args[2]))
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "mission") {
        args.next();
        return rusty_tak::mission::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "directory") {
        args.next();
        return rusty_tak::directory::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "enrollment") {
        args.next();
        return rusty_tak::enrollment::command(&args.collect::<Vec<_>>())
            .map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "profile") {
        args.next();
        return rusty_tak::profile::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "point") {
        args.next();
        return rusty_tak::shared_point::command(&args.collect::<Vec<_>>())
            .map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "channel") {
        args.next();
        return rusty_tak::channel::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "device") {
        args.next();
        return rusty_tak::device::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "history") {
        args.next();
        return rusty_tak::history::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "video") {
        args.next();
        return rusty_tak::video::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "--version") {
        args.next();
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        println!("Rusty TAK {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "--help") {
        println!("{USAGE}");
        println!(
            "Federation: --federation-bind LOOPBACK:PORT --federation-cert PEM --federation-key PEM --federation-ca PEM --federation-peer SHA256 --federation-channel NAME --federation-hostname DNS [--federation-connect LOOPBACK:PORT] [--federation-transport xml|official-v2]; default xml is experimental Rust-only; official-v2 is outgoing-only and requires --federation-connect. Requires --device-store and explicit peer channel membership."
        );
        println!(
            "UDP ingest: --udp-ingest LOOPBACK:PORT --udp-ingest-identity SHA256 (loopback-only; requires --device-store and an enabled device with send grant on at least one channel)."
        );
        println!(
            "Track history: --history-store PATH [--history-retention-hours 1..=8760] (opt-in SQLite WAL CoT track history; requires --device-store; default 168 hours when newly initialized)."
        );
        println!(
            "Video feeds: --video-store PATH (opt-in SQLite WAL channel-scoped video feed catalog served via /Marti/vcm on --https-bind and managed in Admin Console; requires --device-store)."
        );
        println!(
            "Persistent emergencies: --emergency-store PATH [--emergency-max-age-secs 60..=604800] (opt-in SQLite WAL active emergency persistence, late-joiner replay, and browser map alerts; requires --device-store; default 86400 seconds)."
        );
        println!(
            "Geofencing & alerts: --geofence-store PATH (opt-in SQLite WAL channel-scoped polygon geofence rules, real-time crossing evaluation, breach history, and optional TAK b-a-g CoT alerts; requires --device-store)."
        );
        println!(
            "Offline MBTiles: --map-mbtiles PATH (opt-in read-only SQLite .mbtiles tile archive served over mTLS at /map/tiles/{{z}}/{{x}}/{{y}}; requires --map-bind and --map-assets; mutually exclusive with --map-tiles and --map-basemap)."
        );
        println!(
            "Readiness probe: --health-bind LOOPBACK:PORT (loopback-only HTTP/1.1 GET /readyz returning 200 when ready, 503 otherwise)."
        );
        println!(
            "Prometheus metrics: --metrics-bind LOOPBACK:PORT (loopback-only HTTP/1.1 GET /metrics in Prometheus text exposition format 0.0.4; never exposes identities, callsigns, coordinates, or secrets)."
        );
        println!(
            "Container networking: --allow-non-loopback-bind allows --bind to listen on a non-loopback interface for bridged container ports; --health-bind, --metrics-bind, and --udp-ingest remain loopback-only."
        );
        return Ok(());
    }
    let mut options = HashMap::new();
    let mut allow_non_loopback_bind = false;
    while let Some(flag) = args.next() {
        if flag == "--allow-non-loopback-bind" {
            if allow_non_loopback_bind {
                return Err("duplicate option --allow-non-loopback-bind".into());
            }
            allow_non_loopback_bind = true;
            continue;
        }
        if ![
            "--bind",
            "--cert",
            "--key",
            "--client-ca",
            "--device-store",
            "--directory-admission",
            "--directory-config",
            "--encoding",
            "--health-bind",
            "--metrics-bind",
            "--https-bind",
            "--enrollment-ca-key",
            "--profile-store",
            "--map-bind",
            "--map-assets",
            "--map-tiles",
            "--map-basemap",
            "--map-mbtiles",
            "--point-store",
            "--package-store",
            "--plugin-store",
            "--package-origin",
            "--missions",
            "--federation-bind",
            "--federation-transport",
            "--federation-cert",
            "--federation-key",
            "--federation-ca",
            "--federation-peer",
            "--federation-channel",
            "--federation-connect",
            "--federation-hostname",
            "--udp-ingest",
            "--udp-ingest-identity",
            "--history-store",
            "--history-retention-hours",
            "--video-store",
            "--emergency-store",
            "--emergency-max-age-secs",
            "--geofence-store",
        ]
        .contains(&flag.as_str())
        {
            return Err(format!("unknown option {flag}\n{USAGE}"));
        }
        let value = args
            .next()
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("missing value for {flag}\n{USAGE}"))?;
        if options.insert(flag.clone(), value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    for flag in ["--bind", "--cert", "--key", "--client-ca"] {
        if !options.contains_key(flag) {
            return Err(format!("missing required option {flag}\n{USAGE}"));
        }
    }
    let address: SocketAddr = options["--bind"]
        .parse()
        .map_err(|e| format!("invalid --bind address: {e}; use a loopback IP:port"))?;
    let tak_v1 = match options
        .get("--encoding")
        .map(String::as_str)
        .unwrap_or("xml")
    {
        "xml" => false,
        "tak-v1" => true,
        other => {
            return Err(format!(
                "invalid --encoding {other}; expected xml or tak-v1"
            ));
        }
    };
    let mut policy = options
        .get("--device-store")
        .map(|path| rusty_tak::device::Store::open(Path::new(path)))
        .transpose()
        .map_err(|e| e.to_string())?;
    match (
        options.get("--directory-admission").map(String::as_str).unwrap_or("cached"),
        options.get("--directory-config"),
    ) {
        ("cached", None) => (),
        ("fresh", Some(config)) => {
            policy = Some(policy.ok_or("fresh directory admission requires --device-store")?
                .with_fresh_directory(Path::new(config)));
        }
        _ => return Err("use --directory-admission cached, or --directory-admission fresh --directory-config PATH".into()),
    }
    let packages = match (
        options.get("--package-store"),
        options.get("--package-origin"),
    ) {
        (None, None) => None,
        (Some(path), Some(origin)) if options.contains_key("--https-bind") => {
            let authority = origin
                .strip_prefix("https://")
                .ok_or("--package-origin must be an HTTPS origin")?;
            if authority.is_empty()
                || !authority
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:-[]".contains(&b))
            {
                return Err("invalid --package-origin authority".into());
            }
            Some((
                rusty_tak::package::Store::open(Path::new(path)).map_err(|e| e.to_string())?,
                origin.clone(),
                policy.clone().ok_or("packages require --device-store")?,
            ))
        }
        _ => {
            return Err(
                "--package-store and --package-origin require each other and --https-bind".into(),
            );
        }
    };
    let https = match (
        options.get("--https-bind"),
        options.get("--enrollment-ca-key"),
    ) {
        (None, None) => None,
        (Some(address), Some(key)) => {
            let store = policy.clone().ok_or("enrollment requires --device-store")?;
            let enrollment = rusty_tak::enrollment::Enrollment::new(
                store,
                Path::new(&options["--client-ca"]),
                Path::new(key),
            )
            .map_err(|e| e.to_string())?;
            let (listener, config) = rusty_tak::https::bind(
                address.parse().map_err(|_| "invalid --https-bind")?,
                Path::new(&options["--cert"]),
                Path::new(&options["--key"]),
                Path::new(&options["--client-ca"]),
            )
            .map_err(|e| e.to_string())?;
            Some((listener, config, enrollment))
        }
        _ => return Err("--https-bind and --enrollment-ca-key must be supplied together".into()),
    };
    let missions = match options.get("--missions").map(String::as_str) {
        None => None,
        Some("enabled") if https.is_some() => Some(
            rusty_tak::mission::Missions::open(
                policy.clone().ok_or("missions require --device-store")?,
            )
            .map_err(|e| e.to_string())?
            .with_packages(packages.as_ref().map(|(store, _, _)| store.clone())),
        ),
        _ => return Err("--missions accepts enabled and requires --https-bind".into()),
    };
    let plugins = options
        .get("--plugin-store")
        .map(|path| {
            if https.is_none() {
                return Err("--plugin-store requires --https-bind".to_string());
            }
            rusty_tak::plugin::Store::open(Path::new(path)).map_err(|e| e.to_string())
        })
        .transpose()?;
    let profiles = options
        .get("--profile-store")
        .map(|path| {
            if https.is_none() {
                return Err("--profile-store requires --https-bind".to_string());
            }
            rusty_tak::profile::Store::open(Path::new(path)).map_err(|e| e.to_string())
        })
        .transpose()?;
    let federation = if options.keys().any(|k| k.starts_with("--federation-")) {
        if policy.is_none() {
            return Err("federation requires --device-store".into());
        }
        for flag in [
            "--federation-bind",
            "--federation-cert",
            "--federation-key",
            "--federation-ca",
            "--federation-peer",
            "--federation-channel",
            "--federation-hostname",
        ] {
            if !options.contains_key(flag) {
                return Err(format!("missing required option {flag}"));
            }
        }
        Some(
            rusty_tak::federation::Federation::bind(
                options["--federation-bind"]
                    .parse()
                    .map_err(|_| "invalid federation bind")?,
                Path::new(&options["--federation-cert"]),
                Path::new(&options["--federation-key"]),
                Path::new(&options["--federation-ca"]),
                rusty_tak::federation::Peer::new(
                    options["--federation-peer"].clone(),
                    options["--federation-channel"].clone(),
                )
                .map_err(|e| e.to_string())?,
                options
                    .get("--federation-connect")
                    .map(|a| a.parse())
                    .transpose()
                    .map_err(|_| "invalid federation target")?,
                options["--federation-hostname"].clone(),
            )
            .and_then(
                |f| match options.get("--federation-transport").map(String::as_str) {
                    None | Some("xml") => Ok(f),
                    Some("official-v2") => f.use_official_v2(),
                    _ => Err(std::io::Error::other("invalid federation transport")),
                },
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let udp_ingest = match (
        options.get("--udp-ingest"),
        options.get("--udp-ingest-identity"),
    ) {
        (None, None) => None,
        (Some(address), Some(identity)) => {
            if policy.is_none() {
                return Err("UDP ingest requires --device-store".into());
            }
            if options
                .get("--federation-peer")
                .is_some_and(|peer| peer == identity)
            {
                return Err("UDP ingest identity cannot match reserved federation peer".into());
            }
            let addr: SocketAddr = address.parse().map_err(|e| {
                format!("invalid --udp-ingest address: {e}; use a loopback IP:port")
            })?;
            Some(
                rusty_tak::udp_ingest::UdpIngest::bind(addr, identity.clone())
                    .map_err(|e| e.to_string())?,
            )
        }
        _ => {
            return Err("--udp-ingest and --udp-ingest-identity must be supplied together".into());
        }
    };
    let points = match options.get("--point-store") {
        None => None,
        Some(_) if !options.contains_key("--map-bind") => {
            return Err("--point-store requires --map-bind".into());
        }
        Some(path) => Some(std::sync::Arc::new(
            rusty_tak::shared_point::Points::open(
                Path::new(path),
                policy
                    .clone()
                    .ok_or("shared points require --device-store")?,
            )
            .map_err(|e| e.to_string())?,
        )),
    };
    let history_retention = options
        .get("--history-retention-hours")
        .map(|raw| {
            if !options.contains_key("--history-store") {
                return Err("--history-retention-hours requires --history-store".to_string());
            }
            raw.parse::<u32>()
                .map_err(|_| {
                    "invalid --history-retention-hours; expected integer between 1 and 8760"
                        .to_string()
                })
                .and_then(|hours| {
                    rusty_tak::history::validate_retention_hours(hours).map_err(|e| e.to_string())
                })
        })
        .transpose()?;
    let history = options
        .get("--history-store")
        .map(|path| {
            if policy.is_none() {
                return Err("--history-store requires --device-store".to_string());
            }
            rusty_tak::history::Store::open_or_init(Path::new(path), history_retention)
                .map_err(|e| e.to_string())
        })
        .transpose()?;
    let videos = options
        .get("--video-store")
        .map(|path| {
            if policy.is_none() {
                return Err("--video-store requires --device-store".to_string());
            }
            rusty_tak::video::Store::open_or_init(Path::new(path)).map_err(|e| e.to_string())
        })
        .transpose()?;
    let emergency_max_age = options
        .get("--emergency-max-age-secs")
        .map(|raw| {
            if !options.contains_key("--emergency-store") {
                return Err("--emergency-max-age-secs requires --emergency-store".to_string());
            }
            raw.parse::<u64>()
                .map_err(|_| {
                    "invalid --emergency-max-age-secs; expected integer between 60 and 604800"
                        .to_string()
                })
                .and_then(|secs| {
                    rusty_tak::emergency::validate_max_age_secs(secs).map_err(|e| e.to_string())
                })
        })
        .transpose()?;
    let emergencies = options
        .get("--emergency-store")
        .map(|path| {
            if policy.is_none() {
                return Err("--emergency-store requires --device-store".to_string());
            }
            rusty_tak::emergency::Store::open_or_init(Path::new(path), emergency_max_age)
                .map(std::sync::Arc::new)
                .map_err(|e| e.to_string())
        })
        .transpose()?;
    let geofences = options
        .get("--geofence-store")
        .map(|path| {
            if policy.is_none() {
                return Err("--geofence-store requires --device-store".to_string());
            }
            rusty_tak::geofence::Store::open_or_init(Path::new(path))
                .map(std::sync::Arc::new)
                .map_err(|e| e.to_string())
        })
        .transpose()?;
    let monitor = rusty_tak::monitor::Monitor::default();
    let sessions = rusty_tak::relay::SessionRegistry::default();
    let broadcaster = rusty_tak::relay::Broadcaster::default();
    let ca_pem_bytes = std::fs::read(&options["--client-ca"]).map_err(|e| e.to_string())?;
    let udp_ingest_telemetry = udp_ingest
        .as_ref()
        .map(rusty_tak::udp_ingest::UdpIngest::telemetry);
    let federation_telemetry = federation
        .as_ref()
        .map(rusty_tak::federation::Federation::telemetry);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let browser_map = match (options.get("--map-bind"), options.get("--map-assets")) {
        (None, None)
            if !options.contains_key("--map-tiles")
                && !options.contains_key("--map-basemap")
                && !options.contains_key("--map-mbtiles") =>
        {
            None
        }
        (None, None) => {
            return Err(
                "--map-tiles, --map-basemap, and --map-mbtiles require --map-bind and --map-assets"
                    .into(),
            );
        }
        (Some(address), Some(assets)) => {
            let basemap_sources = usize::from(options.contains_key("--map-tiles"))
                + usize::from(options.contains_key("--map-basemap"))
                + usize::from(options.contains_key("--map-mbtiles"));
            if basemap_sources > 1 {
                return Err(
                    "choose at most one of --map-tiles, --map-basemap, or --map-mbtiles".into(),
                );
            }
            let devices = policy
                .clone()
                .ok_or("browser map requires --device-store")?;
            let mbtiles = options
                .get("--map-mbtiles")
                .map(|path| {
                    rusty_tak::mbtiles::MbTiles::open(Path::new(path)).map(std::sync::Arc::new)
                })
                .transpose()
                .map_err(|e| e.to_string())?;
            let map = rusty_tak::browser_map::BrowserMap::open(
                devices,
                Path::new(assets),
                options.get("--map-tiles").map(String::as_str),
                options.get("--map-basemap").map(Path::new),
            )
            .and_then(|map| map.with_mbtiles(mbtiles))
            .map_err(|e| e.to_string())?
            .with_points(points.clone())
            .with_monitor(monitor.clone())
            .with_sessions(sessions.clone())
            .with_broadcaster(broadcaster.clone())
            .with_ca_pem(ca_pem_bytes)
            .with_missions(missions.clone())
            .with_packages(packages.as_ref().map(|(store, _, _)| store.clone()))
            .with_profiles(profiles.clone())
            .with_plugins(plugins.clone())
            .with_history(history.clone())
            .with_videos(videos.clone())
            .with_emergencies(emergencies.clone())
            .with_geofences(geofences.clone())
            .with_udp_ingest_telemetry(udp_ingest_telemetry.clone())
            .with_federation_telemetry(federation_telemetry.clone())
            .with_stop(stop.clone());
            // Every map route requires an admitted client certificate, so the
            // operator may expose it to the local network.
            let (listener, tls) = rusty_tak::https::bind_network(
                address.parse().map_err(|_| "invalid --map-bind")?,
                Path::new(&options["--cert"]),
                Path::new(&options["--key"]),
                Path::new(&options["--client-ca"]),
            )
            .map_err(|e| e.to_string())?;
            Some((listener, tls, std::sync::Arc::new(map)))
        }
        _ => return Err("--map-bind and --map-assets must be supplied together".into()),
    };
    let health = options
        .get("--health-bind")
        .map(|address| {
            let addr: SocketAddr = address.parse().map_err(|e| {
                format!("invalid --health-bind address: {e}; use a loopback IP:port")
            })?;
            rusty_tak::monitor::HealthServer::bind(addr).map_err(|e| e.to_string())
        })
        .transpose()?;
    let metrics = options
        .get("--metrics-bind")
        .map(|address| {
            let addr: SocketAddr = address.parse().map_err(|e| {
                format!("invalid --metrics-bind address: {e}; use a loopback IP:port")
            })?;
            rusty_tak::metrics::MetricsServer::bind(addr).map_err(|e| e.to_string())
        })
        .transpose()?;
    let (listener, config) = if allow_non_loopback_bind {
        rusty_tak::listener::bind_network(
            address,
            Path::new(&options["--cert"]),
            Path::new(&options["--key"]),
            Path::new(&options["--client-ca"]),
        )
    } else {
        rusty_tak::listener::bind(
            address,
            Path::new(&options["--cert"]),
            Path::new(&options["--key"]),
            Path::new(&options["--client-ca"]),
        )
    }
    .map_err(|e| e.to_string())?;
    let mut configuration = std::fs::read(&options["--cert"]).map_err(|e| e.to_string())?;
    configuration.extend(std::fs::read(&options["--client-ca"]).map_err(|e| e.to_string())?);
    configuration.extend(address.to_string().as_bytes());
    if allow_non_loopback_bind {
        configuration.extend(b"non_loopback_bind");
    }
    if let Some(address) = options.get("--health-bind") {
        configuration.extend(b"health_bind:");
        configuration.extend(address.as_bytes());
    }
    if let Some(address) = options.get("--metrics-bind") {
        configuration.extend(b"metrics_bind:");
        configuration.extend(address.as_bytes());
    }
    configuration.extend(if tak_v1 {
        b"tak-v1".as_slice()
    } else {
        b"xml".as_slice()
    });
    if let Some(address) = options.get("--https-bind") {
        configuration.extend(b"enrollment_https:");
        configuration.extend(address.as_bytes());
    }
    if let Some(path) = options.get("--device-store") {
        configuration.extend(path.as_bytes());
    }
    configuration.extend(
        options
            .get("--directory-admission")
            .map(String::as_str)
            .unwrap_or("cached")
            .as_bytes(),
    );
    if let Some(path) = options.get("--directory-config") {
        configuration.extend(path.as_bytes());
    }
    if let Some(path) = options.get("--profile-store") {
        configuration.extend(b"profiles:");
        configuration.extend(path.as_bytes());
    }
    if let Some(path) = options.get("--plugin-store") {
        configuration.extend(b"plugins:");
        configuration.extend(path.as_bytes());
    }
    if let Some((_, origin, _)) = &packages {
        configuration.extend(b"packages:");
        configuration.extend(origin.as_bytes());
        configuration.extend(options["--package-store"].as_bytes());
    }
    if missions.is_some() {
        configuration.extend(b"missions:enabled");
    }
    configuration.extend(if policy.is_some() {
        b"managed".as_slice()
    } else {
        b"ca_only".as_slice()
    });
    if let Some(f) = &federation {
        println!(
            "Federation transport configured on {}",
            f.local_addr().map_err(|e| e.to_string())?
        );
        for flag in [
            "--federation-peer",
            "--federation-transport",
            "--federation-channel",
            "--federation-bind",
            "--federation-connect",
            "--federation-hostname",
        ] {
            if let Some(value) = options.get(flag) {
                configuration.extend(flag.as_bytes());
                configuration.extend(value.as_bytes());
            }
        }
        configuration
            .extend(std::fs::read(&options["--federation-ca"]).map_err(|e| e.to_string())?);
        configuration
            .extend(std::fs::read(&options["--federation-cert"]).map_err(|e| e.to_string())?);
    }
    if let Some(address) = options.get("--map-bind") {
        configuration.extend(b"browser_map:");
        configuration.extend(address.as_bytes());
        if let Some(basemap) = options.get("--map-basemap") {
            configuration.extend(b"basemap:");
            configuration.extend(basemap.as_bytes());
        }
        if let Some(mbtiles) = options.get("--map-mbtiles") {
            configuration.extend(b"mbtiles:");
            configuration.extend(mbtiles.as_bytes());
        }
        if let Some(store) = options.get("--point-store") {
            configuration.extend(b"points:");
            configuration.extend(store.as_bytes());
        }
    }
    if let Some(ingest) = &udp_ingest {
        configuration.extend(b"udp_ingest:");
        configuration.extend(options["--udp-ingest"].as_bytes());
        configuration.extend(b":");
        configuration.extend(ingest.identity().as_bytes());
    }
    if let Some(path) = options.get("--history-store") {
        configuration.extend(b"history:");
        configuration.extend(path.as_bytes());
        if let Some(hours) = history_retention {
            configuration.extend(b":");
            configuration.extend(hours.to_string().as_bytes());
        }
    }
    if let Some(path) = options.get("--video-store") {
        configuration.extend(b"videos:");
        configuration.extend(path.as_bytes());
    }
    if let Some(path) = options.get("--emergency-store") {
        configuration.extend(b"emergencies:");
        configuration.extend(path.as_bytes());
        if let Some(secs) = emergency_max_age {
            configuration.extend(b":");
            configuration.extend(secs.to_string().as_bytes());
        }
    }
    if let Some(path) = options.get("--geofence-store") {
        configuration.extend(b"geofences:");
        configuration.extend(path.as_bytes());
    }
    rusty_tak::audit::configuration(&configuration);
    println!(
        "Listening on {}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    if let Some(ingest) = &udp_ingest {
        println!(
            "UDP CoT ingest listening on {}",
            ingest.local_addr().map_err(|e| e.to_string())?
        );
    }
    let metrics_registry = rusty_tak::metrics::MetricsRegistry {
        monitor: monitor.clone(),
        sse_clients: browser_map.as_ref().map(|(_, _, map)| map.sse_clients()),
        udp_ingest: udp_ingest_telemetry,
        federation: federation_telemetry,
        devices: policy.clone(),
        points: points.clone(),
        history: history.clone(),
        videos: videos.clone(),
        emergencies: emergencies.clone(),
        geofences: geofences.clone(),
        missions: missions.clone(),
        packages: packages.as_ref().map(|(store, _, _)| store.clone()),
        profiles: profiles.clone(),
        plugins: plugins.clone(),
    };
    let mission_events = missions.clone();
    if let Some((listener, config, enrollment)) = https {
        let devices = policy.clone().expect("HTTPS requires device policy");
        println!(
            "HTTPS listening on {}",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        std::thread::spawn(move || {
            if rusty_tak::https::serve(listener, config, move |request| {
                let path = request.target.split('?').next().unwrap_or(&request.target);
                if path == "/Marti/vcm" || path.starts_with("/Marti/vcm/") {
                    return match &videos {
                        Some(store) => store.route(&devices, &request),
                        None => rusty_tak::https::Response::empty(404),
                    };
                }
                if path == "/Marti/api/missions"
                    || path.starts_with("/Marti/api/missions/")
                    || path.starts_with("/Marti/api/cot/xml/")
                {
                    return match &missions {
                        Some(missions) => missions.handle(request),
                        None => rusty_tak::https::Response::empty(404),
                    };
                }
                if matches!(
                    path,
                    "/Marti/api/device/profile/connection" | "/api/connection"
                ) {
                    return match &profiles {
                        Some(profiles) => {
                            let response = profiles.handle(
                                &devices,
                                request.verified_client_leaf.as_deref(),
                                &request.method,
                                &request.target,
                            );
                            rusty_tak::https::Response {
                                status: response.status,
                                content_type: response.content_type.unwrap_or("text/plain"),
                                body: response.body,
                                headers: response
                                    .sha256
                                    .into_iter()
                                    .map(|digest| ("ETag", format!("\"{digest}\"")))
                                    .collect(),
                            }
                        }
                        None => rusty_tak::https::Response::empty(404),
                    };
                }
                if path == "/api/packages" || path.starts_with("/api/packages/") {
                    return match &plugins {
                        Some(store) => store.route(&devices, &request),
                        None => rusty_tak::https::Response::empty(404),
                    };
                }
                if let Some((store, origin, _)) = &packages
                    && let Some(response) = store.route(&devices, origin, &request)
                {
                    return response;
                }
                enrollment.handle(request)
            })
            .is_err()
            {
                eprintln!("HTTPS listener stopped");
            }
        });
    }
    let map_events = browser_map.as_ref().map(|(_, _, map)| map.clone());
    let map_shutdown = map_events.clone();
    if let Some((listener, config, map)) = browser_map {
        println!(
            "Browser map listening on {}",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        std::thread::spawn(move || {
            if rusty_tak::https::serve_with_stream_options(
                listener,
                config,
                rusty_tak::https::Options::browser_map(),
                move |request| map.handle_stream(request),
            )
            .is_err()
            {
                eprintln!("Browser map listener stopped");
            }
        });
    }
    let stopping = stop.clone();
    let map_shutdown_signal = map_shutdown.clone();
    ctrlc::set_handler(move || {
        stopping.store(true, std::sync::atomic::Ordering::Release);
        if let Some(map) = &map_shutdown_signal {
            map.shutdown();
        }
    })
    .map_err(|e| format!("install shutdown handler: {e}"))?;
    let health_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let health_worker = match health {
        Some(server) => {
            println!(
                "Health probe listening on {}",
                server.local_addr().map_err(|e| e.to_string())?
            );
            let monitor = monitor.clone();
            let health_stop = health_stop.clone();
            Some(std::thread::spawn(move || {
                if server.serve(monitor, health_stop).is_err() {
                    eprintln!("Health probe listener stopped");
                }
            }))
        }
        None => None,
    };
    let metrics_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let metrics_worker = match metrics {
        Some(server) => {
            println!(
                "Metrics listening on {}",
                server.local_addr().map_err(|e| e.to_string())?
            );
            let metrics_stop = metrics_stop.clone();
            Some(std::thread::spawn(move || {
                if server.serve(metrics_registry, metrics_stop).is_err() {
                    eprintln!("Metrics listener stopped");
                }
            }))
        }
        None => None,
    };
    let udp_mission_events = mission_events.clone();
    let udp_map_events = map_events.clone();
    let peer_map_events = map_events.clone();
    let history_events = history.clone().zip(policy.clone());
    let udp_history_events = history.zip(policy.clone());
    let geofence_events = geofences.clone().zip(policy.clone());
    let udp_geofence_events = geofences.clone().zip(policy.clone());
    let peer_geofence_events = geofences.zip(policy.clone());
    let federation_scope = federation.as_ref().map(|_| {
        (
            options["--federation-peer"].clone(),
            options["--federation-channel"].clone(),
        )
    });
    let udp_federation_scope = federation_scope.clone();
    let peer_federation_scope = federation_scope.clone();
    let cot_broadcaster = broadcaster.clone();
    let udp_cot_broadcaster = broadcaster.clone();
    let peer_cot_broadcaster = broadcaster.clone();

    fn evaluate_geofences(
        geofences: &rusty_tak::geofence::Store,
        devices: &rusty_tak::device::Store,
        broadcaster: &rusty_tak::relay::Broadcaster,
        map: Option<&std::sync::Arc<rusty_tak::browser_map::BrowserMap>>,
        federation_scope: Option<&(String, String)>,
        sender_id: &str,
        event: &[u8],
    ) {
        let channel_scope = federation_scope
            .filter(|(peer_id, _)| peer_id == sender_id)
            .map(|(_, ch)| ch.as_str());
        match geofences.evaluate_identity(devices, sender_id, channel_scope, event, None) {
            Ok(breaches) if !breaches.is_empty() => {
                for triggered in &breaches {
                    if triggered.broadcast_cot {
                        let cot = rusty_tak::geofence::build_alert_cot(&triggered.breach);
                        broadcaster.publish_channel(
                            devices,
                            &triggered.breach.channel,
                            std::sync::Arc::new(cot),
                        );
                    }
                }
                if let Some(map) = map {
                    map.notify_change();
                }
            }
            Ok(_) => {}
            Err(_) => eprintln!("Geofence evaluation failed"),
        }
    }

    let serve_result = rusty_tak::server::serve_with_peer_events(
        listener,
        config,
        policy,
        rusty_tak::server::Limits {
            tak_v1,
            ..Default::default()
        },
        stop,
        monitor,
        federation,
        points,
        udp_ingest,
        emergencies,
        Some(sessions),
        Some(broadcaster),
        move |leaf, event| {
            if let Some(missions) = &mission_events
                && missions.observe(leaf, event).is_err()
            {
                eprintln!("Mission event snapshot failed");
            }
            if let Some(map) = &map_events {
                let _ = map.observe(leaf, event);
            }
            if let Some((history, devices)) = &history_events
                && history.observe(devices, leaf, event).is_err()
            {
                eprintln!("Track history recording failed");
            }
            if let Some((geofences, devices)) = &geofence_events {
                let sender_id = rusty_tak::device::identity(leaf);
                evaluate_geofences(
                    geofences,
                    devices,
                    &cot_broadcaster,
                    map_events.as_ref(),
                    federation_scope.as_ref(),
                    &sender_id,
                    event,
                );
            }
            println!("Accepted CoT event ({} bytes)", event.len());
        },
        move |identity, event| {
            if let Some(missions) = &udp_mission_events
                && missions.observe_identity(identity, event).is_err()
            {
                eprintln!("Mission event snapshot failed");
            }
            if let Some(map) = &udp_map_events {
                let _ = map.observe_identity(identity, event);
            }
            if let Some((history, devices)) = &udp_history_events
                && history.observe_identity(devices, identity, event).is_err()
            {
                eprintln!("Track history recording failed");
            }
            if let Some((geofences, devices)) = &udp_geofence_events {
                evaluate_geofences(
                    geofences,
                    devices,
                    &udp_cot_broadcaster,
                    udp_map_events.as_ref(),
                    udp_federation_scope.as_ref(),
                    identity,
                    event,
                );
            }
            println!("Accepted CoT event ({} bytes)", event.len());
        },
        move |leaf, event| {
            if let Some((geofences, devices)) = &peer_geofence_events {
                let sender_id = rusty_tak::device::identity(leaf);
                evaluate_geofences(
                    geofences,
                    devices,
                    &peer_cot_broadcaster,
                    peer_map_events.as_ref(),
                    peer_federation_scope.as_ref(),
                    &sender_id,
                    event,
                );
            }
        },
    )
    .map_err(|e| e.to_string());
    if let Some(map) = &map_shutdown {
        map.shutdown();
        let drain_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while map.sse_clients().load(std::sync::atomic::Ordering::Acquire) > 0
            && std::time::Instant::now() < drain_deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    health_stop.store(true, std::sync::atomic::Ordering::Release);
    metrics_stop.store(true, std::sync::atomic::Ordering::Release);
    if let Some(worker) = health_worker {
        let _ = worker.join();
    }
    if let Some(worker) = metrics_worker {
        let _ = worker.join();
    }
    serve_result?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
