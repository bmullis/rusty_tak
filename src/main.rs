use std::{collections::HashMap, env, net::SocketAddr, path::Path, process::ExitCode};

const USAGE: &str = "Usage: rusty-tak --bind 127.0.0.1:8089 --cert SERVER.pem --key SERVER-key.pem --client-ca CLIENT-CA.pem [--device-store PATH] [--encoding xml|tak-v1] (or: device init|create|disable|list --store PATH)";

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "profile") {
        args.next();
        return rusty_tak::profile::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
    }
    if args.peek().is_some_and(|arg| arg == "device") {
        args.next();
        return rusty_tak::device::command(&args.collect::<Vec<_>>()).map_err(|e| e.to_string());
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
        return Ok(());
    }
    let mut options = HashMap::new();
    while let Some(flag) = args.next() {
        if ![
            "--bind",
            "--cert",
            "--key",
            "--client-ca",
            "--device-store",
            "--encoding",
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
    let policy = options
        .get("--device-store")
        .map(|path| rusty_tak::device::Store::open(Path::new(path)))
        .transpose()
        .map_err(|e| e.to_string())?;
    let (listener, config) = rusty_tak::listener::bind(
        address,
        Path::new(&options["--cert"]),
        Path::new(&options["--key"]),
        Path::new(&options["--client-ca"]),
    )
    .map_err(|e| e.to_string())?;
    let mut configuration = std::fs::read(&options["--cert"]).map_err(|e| e.to_string())?;
    configuration.extend(std::fs::read(&options["--client-ca"]).map_err(|e| e.to_string())?);
    configuration.extend(address.to_string().as_bytes());
    configuration.extend(if tak_v1 {
        b"tak-v1".as_slice()
    } else {
        b"xml".as_slice()
    });
    if let Some(path) = options.get("--device-store") {
        configuration.extend(path.as_bytes());
    }
    configuration.extend(if policy.is_some() {
        b"managed".as_slice()
    } else {
        b"ca_only".as_slice()
    });
    rusty_tak::audit::configuration(&configuration);
    println!(
        "Listening on {}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopping = stop.clone();
    ctrlc::set_handler(move || stopping.store(true, std::sync::atomic::Ordering::Release))
        .map_err(|e| format!("install shutdown handler: {e}"))?;
    rusty_tak::server::serve(
        listener,
        config,
        policy,
        rusty_tak::server::Limits {
            tak_v1,
            ..Default::default()
        },
        stop,
        |_, event| println!("Accepted CoT event ({} bytes)", event.len()),
    )
    .map_err(|e| e.to_string())?;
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
