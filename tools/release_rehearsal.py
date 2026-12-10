"""Build and exercise HEAD offline in a fresh directory outside the checkout.

Usage: python3 tools/release_rehearsal.py /absolute/new/private/directory
Requires Python 3.11+, installed Rust 1.94.1/rustfmt/clippy and cached crates.
Never publishes, installs tools, or reads existing operator credentials/data.
"""

import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tomllib


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    repo = Path(__file__).resolve().parents[1]
    destination = Path(sys.argv[1]).resolve()
    if destination == repo or repo in destination.parents:
        raise SystemExit("Release output must be outside the checkout")
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=repo):
        raise SystemExit("Commit all source changes before rehearsing HEAD")
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=repo, text=True
    ).strip()
    os.umask(0o077)
    destination.mkdir(mode=0o700, parents=True, exist_ok=False)
    snapshot = destination / "source.tar"
    subprocess.run(
        ["git", "archive", "--format=tar", "-o", str(snapshot), revision],
        cwd=repo, check=True,
    )
    source = destination / "source"
    source.mkdir()
    with tarfile.open(snapshot) as archive:
        archive.extractall(source, filter="data")
    target = destination / "target"
    environment = dict(os.environ, CARGO_INCREMENTAL="0", CARGO_TARGET_DIR=str(target))
    # Keep generated fixture credentials and SQLite state outside Git as well.
    temporary = destination / "tmp"
    temporary.mkdir()
    environment.update(TMPDIR=str(temporary), TMP=str(temporary), TEMP=str(temporary))
    manifest = {
        "schema": "rusty-tak-local-release-v1",
        "revision": revision,
        "source_tar_sha256": digest(snapshot),
        "cargo_lock_sha256": digest(source / "Cargo.lock"),
        "rust_toolchain_sha256": digest(source / "rust-toolchain.toml"),
        "platform": platform.platform(),
        "python": sys.version,
        "environment": {"CARGO_INCREMENTAL": "0", "cargo_network": "offline"},
        "commands": [],
    }
    commands = [
        ("rustc", ["rustc", "-Vv"]),
        ("cargo", ["cargo", "-V"]),
        ("build", ["cargo", "build", "--release", "--frozen", "--offline"]),
        ("test", ["cargo", "test", "--release", "--frozen", "--offline"]),
        ("fmt", ["cargo", "fmt", "--check"]),
        ("clippy", ["cargo", "clippy", "--release", "--frozen", "--offline", "--all-targets", "--", "-D", "warnings"]),
        ("state-backup", [sys.executable, "tools/test_state_backup.py"]),
        ("version", [str(target / "release/rusty-tak"), "--version"]),
    ]
    for name, command in commands:
        print(f"Running {name}", flush=True)
        log = destination / f"{name}.log"
        with log.open("w") as output:
            result = subprocess.run(command, cwd=source, env=environment,
                                    stdout=output, stderr=subprocess.STDOUT)
        manifest["commands"].append({
            "name": name, "argv": command, "exit_code": result.returncode,
            "log": log.name, "sha256": digest(log),
        })
        (destination / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        if result.returncode:
            raise SystemExit(f"{name} failed; inspect {log}")
    inventory = destination / "dependencies.json"
    inventory.write_text(json.dumps(tomllib.loads((source / "Cargo.lock").read_text()), indent=2) + "\n")
    artifact = destination / "rusty-tak"
    shutil.copy2(target / "release/rusty-tak", artifact)
    manifest.update(artifact={"file": artifact.name, "sha256": digest(artifact)},
                    dependencies={"file": inventory.name, "sha256": digest(inventory)},
                    result="passed")
    (destination / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    files = [snapshot, artifact, inventory, destination / "manifest.json"]
    files.extend(sorted(destination.glob("*.log")))
    (destination / "SHA256SUMS").write_text("".join(f"{digest(p)}  {p.name}\n" for p in files))
    print(f"PASS: {destination}", flush=True)


if __name__ == "__main__":
    main()
