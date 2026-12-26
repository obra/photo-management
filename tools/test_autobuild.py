"""Small red/green staging contracts with fake binaries; never build Rust."""
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("autobuild", ROOT / "tools/autobuild.py")
autobuild = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(autobuild)


class AutobuildTest(unittest.TestCase):
    def test_licensed_linux_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binaries = root / "binaries"
            binaries.mkdir()
            for name in ("teststrip", "teststrip-cli"):
                path = binaries / name
                path.write_text("not a real executable")
                path.chmod(0o755)
            stage = root / "stage"
            app, cli = autobuild.stage_payload(ROOT, binaries, stage, "linux-x86_64", "test-source")
            self.assertEqual(app.parent, cli.parent)
            for name in ("LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "OFL-Inter.txt", "ALPHA.txt"):
                self.assertTrue((stage / name).is_file(), name)
            self.assertIn("disposable", (stage / "ALPHA.txt").read_text())
            archive = autobuild.archive_payload(stage, root / "test.tar.gz", "linux-x86_64")
            import tarfile
            with tarfile.open(archive) as tar:
                member = tar.getmember("stage/teststrip-cli")
                if os.name != 'nt':
                    self.assertTrue(member.mode & 0o111)

    def test_missing_binary_refuses(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaises(FileNotFoundError):
                autobuild.stage_payload(ROOT, root, root / "stage", "linux-x86_64", "test-source")

    def test_mac_bundle_licences_and_metadata(self):
        import plistlib
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("teststrip", "teststrip-cli"):
                (root / name).write_bytes(b"test fixture")
            stage = root / "stage"
            app, cli = autobuild.stage_payload(ROOT, root, stage, "macos-arm64", "test-source")
            self.assertEqual(app.name, "Teststrip")
            self.assertEqual(cli.name, "teststrip-cli")
            contents = app.parents[1]
            with (contents / "Info.plist").open("rb") as f:
                info = plistlib.load(f)
            self.assertEqual(info["CFBundleExecutable"], app.name)
            self.assertEqual(info["TeststripBuildCommit"], "test-source")
            self.assertTrue((contents / "Resources/Licenses/NOTICE").is_file())

    def test_windows_portable_zip_includes_notice_and_exes(self):
        import zipfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("teststrip.exe", "teststrip-cli.exe"):
                (root / name).write_bytes(b"test fixture")
            stage = root / "stage"
            autobuild.stage_payload(ROOT, root, stage, "windows-x64", "test-source")
            archive = autobuild.archive_payload(stage, root / "test.zip", "windows-x64")
            with zipfile.ZipFile(archive) as z:
                for name in ("teststrip.exe", "teststrip-cli.exe", "NOTICE", "ALPHA.txt"):
                    self.assertIn("stage/" + name, z.namelist())

    def test_payload_allowlist_omits_unrelated_binary_directory_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("teststrip", "teststrip-cli", ".local", "unrelated-photo.jpg"):
                (root / name).write_bytes(b"test fixture")
            stage = root / "stage"
            autobuild.stage_payload(ROOT, root, stage, "linux-x86_64", "test-source")
            self.assertEqual(
                {p.name for p in stage.iterdir()},
                {"teststrip", "teststrip-cli", "README.md", "LICENSE-MIT",
                 "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "OFL-Inter.txt",
                 "ICON-LICENSE.txt", "ALPHA.txt", "BUILD-SOURCE.txt"},
            )
