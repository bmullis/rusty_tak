#!/usr/bin/env python3
"""Offline SQLite dataset backup/restore. See docs/state-recovery.md."""

import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3


STORES = ("devices", "packages", "profiles")
OPTIONAL_STORES = ("history", "videos", "emergencies", "geofences")
ALLOWED_STORES = STORES + OPTIONAL_STORES


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(path):
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError(f"SQLite integrity check failed: {path.name}")


def sync(path):
    with path.open("rb") as stream:
        os.fsync(stream.fileno())


def sync_dir(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def transfer(destination, write):
    # Exclusive creation: neither a working dataset nor a previous failed attempt
    # can be overwritten. Completion is published only after all files validate.
    destination.mkdir(mode=0o700)
    write(destination)
    sync_dir(destination)
    with (destination / "COMPLETE").open("x") as marker:
        marker.write("rusty-tak-state-v1\n")
        marker.flush()
        os.fsync(marker.fileno())
    sync_dir(destination)
    sync_dir(destination.parent)


def backup(args):
    selected = list(STORES)
    for name in OPTIONAL_STORES:
        if getattr(args, name, None) is not None:
            selected.append(name)

    def write(destination):
        manifest = {"format": 1, "sha256": {}}
        for name in selected:
            source = getattr(args, name)
            target = destination / name
            # SQLite backup includes committed WAL data and recovers journals;
            # quiescing ALL writers supplies the cross-store consistency boundary.
            with closing(sqlite3.connect(source.resolve().as_uri() + "?mode=ro", uri=True)) as src:
                with closing(sqlite3.connect(target)) as dst:
                    src.backup(dst)
            check(target)
            sync(target)
            manifest["sha256"][name] = digest(target)
        (destination / "manifest.json").write_text(json.dumps(manifest, sort_keys=True) + "\n")
        sync(destination / "manifest.json")
    transfer(args.destination, write)


def restore(args):
    source = args.source
    if (source / "COMPLETE").read_text() != "rusty-tak-state-v1\n":
        raise ValueError("backup is incomplete")
    manifest = json.loads((source / "manifest.json").read_text())
    names = set(manifest.get("sha256", {}))
    if (
        manifest.get("format") != 1
        or not set(STORES).issubset(names)
        or not names.issubset(set(ALLOWED_STORES))
    ):
        raise ValueError("unsupported backup manifest")
    ordered = [name for name in ALLOWED_STORES if name in names]

    def write(destination):
        for name in ordered:
            if (source / name).is_symlink():
                raise ValueError("backup stores must be regular files")
            target = destination / name
            shutil.copyfile(source / name, target)
            if digest(target) != manifest["sha256"][name]:
                raise ValueError(f"digest mismatch: {name}")
            check(target)
            sync(target)
        shutil.copyfile(source / "manifest.json", destination / "manifest.json")
        sync(destination / "manifest.json")
    transfer(args.destination, write)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    save = commands.add_parser("backup", help="requires all server and operator writers stopped")
    for name in STORES:
        save.add_argument("--" + name, type=Path, required=True)
    for name in OPTIONAL_STORES:
        save.add_argument("--" + name, type=Path, required=False, default=None)
    save.add_argument("--writers-stopped", action="store_true", required=True)
    load = commands.add_parser("restore", help="restore into a NEW directory; never overwrite live state")
    load.add_argument("source", type=Path)
    for command in (save, load):
        command.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        (backup if args.command == "backup" else restore)(args)
    except (OSError, ValueError, KeyError, sqlite3.Error) as error:
        parser.exit(1, f"{error}\nIncomplete destinations must not be activated.\n")
    print(f"Complete: {args.destination}")


if __name__ == "__main__":
    main()
