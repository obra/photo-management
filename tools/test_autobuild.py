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
            for name in ("LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "OFL-Inter.txt", "OFL-NotoSerif.txt", "OFL-CormorantGaramond.txt", "ALPHA.txt"):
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
                 "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "OFL-Inter.txt", "OFL-NotoSerif.txt", "OFL-CormorantGaramond.txt",
                 "ICON-LICENSE.txt", "ALPHA.txt", "BUILD-SOURCE.txt"},
            )

    def test_cli_only_candidate_archive_is_exact_and_licensed(self):
        import tarfile
        source = "0123456789abcdef0123456789abcdef01234567"
        expected = {"teststrip-cli", "README.md", "LICENSE-MIT", "LICENSE-APACHE",
                    "NOTICE", "ATTRIBUTION.md", "OFL-Inter.txt", "OFL-NotoSerif.txt", "OFL-CormorantGaramond.txt", "ICON-LICENSE.txt",
                    "ALPHA.txt", "BUILD-SOURCE.txt"}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binaries = root / "binaries"
            binaries.mkdir()
            binary = binaries / "teststrip-cli"
            binary.write_text("not a real executable")
            binary.chmod(0o755)
            (binaries / "unrelated-photo.jpg").write_bytes(b"test fixture")
            stage = root / "candidate"
            app, cli = autobuild.stage_payload(ROOT, binaries, stage, "linux-x86_64",
                                               source, cli_only=True)
            self.assertIsNone(app)
            self.assertEqual(cli, stage / binary.name)
            self.assertEqual({p.name for p in stage.iterdir()}, expected)
            self.assertEqual((stage / "BUILD-SOURCE.txt").read_text(),
                             source + "\nlinux-x86_64\n")
            self.assertIn("Pre-merge CLI proof only", (stage / "ALPHA.txt").read_text())
            self.assertIn("disposable", (stage / "ALPHA.txt").read_text())
            archive = autobuild.archive_payload(stage, root / "test.tar.gz", "linux-x86_64")
            with tarfile.open(archive) as tar:
                regular = {m.name for m in tar.getmembers() if m.isfile()}
                self.assertEqual(regular, {f"candidate/{name}" for name in expected})
                if os.name != 'nt':
                    self.assertTrue(tar.getmember("candidate/teststrip-cli").mode & 0o111)

    def test_cli_only_refuses_non_linux_or_missing_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage = root / "stage"
            for target in ("macos-arm64", "windows-x64"):
                with self.subTest(target=target), self.assertRaises(ValueError):
                    autobuild.stage_payload(ROOT, root, stage, target, "test-source", cli_only=True)
            with self.assertRaises(FileNotFoundError):
                autobuild.stage_payload(ROOT, root, stage, "linux-x86_64", "test-source", cli_only=True)
            self.assertFalse(stage.exists())

    def test_cli_only_native_checks_execute_only_the_cli(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "teststrip-cli"
            header = bytearray(20)
            header[:6] = b"\x7fELF\x02\x01"
            header[18:20] = (62).to_bytes(2, "little")
            cli.write_bytes(header)
            with patch.object(autobuild.platform, "system", return_value="Linux"), \
                 patch.object(autobuild.platform, "machine", return_value="x86_64"), \
                 patch.object(autobuild, "run", return_value=SimpleNamespace(stdout="0.24.0\n")) as run:
                autobuild.check_native(None, cli, "linux-x86_64")
                autobuild.smoke(None, cli, "linux-x86_64", "0.24.0")
                self.assertEqual([call.args for call in run.call_args_list],
                                 [("ldd", cli), (cli, "--version"), (cli, "--help")])
