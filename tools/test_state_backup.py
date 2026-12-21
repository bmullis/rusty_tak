"""Recovery checks and deterministic subprocess interruption fixture."""

import argparse
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
import state_backup as recovery


def interrupted_restore(source, destination):
    original = recovery.shutil.copyfile

    def copy_then_pause(src, dst):
        original(src, dst)
        # A real restore process is killed after its first file is written.
        # No interruption hooks are exposed by the operator command.
        print("first store copied", flush=True)
        signal.pause()

    with patch.object(recovery.shutil, "copyfile", copy_then_pause):
        recovery.restore(argparse.Namespace(source=Path(source), destination=Path(destination)))


class RecoveryTests(unittest.TestCase):
    def test_wal_interruption_corruption_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sources = {}
            connections = []
            try:
                for name in recovery.STORES:
                    path = root / name
                    sources[name] = path
                    db = sqlite3.connect(path)
                    connections.append(db)
                    db.execute("PRAGMA journal_mode=WAL")
                    db.execute("CREATE TABLE fixture(value BLOB)")
                    db.execute("INSERT INTO fixture VALUES(?)", (b"synthetic blob",))
                    db.commit()
                    self.assertTrue(Path(str(path) + "-wal").exists())
                # No active writer, but deliberately retain committed WAL files.
                snapshot = root / "backup"
                recovery.backup(argparse.Namespace(destination=snapshot, **sources))
                partial = root / "interrupted"
                child = subprocess.Popen(
                    [sys.executable, __file__, "--interrupt", str(snapshot), str(partial)],
                    stdout=subprocess.PIPE, text=True,
                )
                try:
                    self.assertEqual(child.stdout.readline().strip(), "first store copied")
                    child.kill()
                    child.wait(timeout=5)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.wait()
                    child.stdout.close()
                self.assertFalse((partial / "COMPLETE").exists())
                for db in connections:
                    self.assertEqual(db.execute("SELECT value FROM fixture").fetchone()[0], b"synthetic blob")
                restored = root / "restored"
                recovery.restore(argparse.Namespace(source=snapshot, destination=restored))
                for name in recovery.STORES:
                    with sqlite3.connect(restored / name) as db:
                        self.assertEqual(db.execute("SELECT value FROM fixture").fetchone()[0], b"synthetic blob")
                with self.assertRaises(FileExistsError):
                    recovery.restore(argparse.Namespace(source=snapshot, destination=restored))
                (snapshot / "profiles").write_bytes(b"damaged")
                bad = root / "bad"
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    recovery.restore(argparse.Namespace(source=snapshot, destination=bad))
                self.assertFalse((bad / "COMPLETE").exists())
                self.assertTrue((restored / "COMPLETE").exists())
            finally:
                for db in connections:
                    db.close()

    def test_optional_stores_backup_and_restore(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sources = {}
            connections = []
            try:
                self.assertIn("emergencies", recovery.OPTIONAL_STORES)
                self.assertIn("geofences", recovery.OPTIONAL_STORES)
                for name in recovery.ALLOWED_STORES:
                    path = root / name
                    sources[name] = path
                    db = sqlite3.connect(path)
                    connections.append(db)
                    db.execute("PRAGMA journal_mode=WAL")
                    db.execute("CREATE TABLE fixture(value TEXT)")
                    db.execute("INSERT INTO fixture VALUES(?)", (f"data-{name}",))
                    db.commit()
                snapshot = root / "backup-with-optional-stores"
                recovery.backup(argparse.Namespace(destination=snapshot, **sources))
                restored = root / "restored-with-optional-stores"
                recovery.restore(argparse.Namespace(source=snapshot, destination=restored))
                for name in recovery.ALLOWED_STORES:
                    with sqlite3.connect(restored / name) as db:
                        self.assertEqual(
                            db.execute("SELECT value FROM fixture").fetchone()[0],
                            f"data-{name}",
                        )
            finally:
                for db in connections:
                    db.close()


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--interrupt":
        interrupted_restore(*sys.argv[2:])
    else:
        unittest.main()
