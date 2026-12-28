"""Small red/green staging contracts with fake binaries; never build Rust."""
import importlib.util
import sys
import os
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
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

    def test_embedded_nima_variant_stages_only_legal_provenance_not_raw_data(self):
        import json
        from unittest.mock import patch
        from nima_pack.proof_gate import ID, SOURCE, RAW_BYTES
        source = "0123456789abcdef0123456789abcdef01234567"
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"GITHUB_RUN_ID":"123"}):
            root = Path(tmp)
            bins = root / "bins"
            bins.mkdir()
            for name in ("teststrip", "teststrip-cli"):
                (bins / name).write_bytes(b"packaging fixture only")
            data = root / "data"
            data.mkdir()
            # Sparse, deliberately non-graph fixture for packaging shape only;
            # native embedded-model smoke cannot accept it.
            with (data / "model.onnx").open("wb") as f:
                f.truncate(RAW_BYTES)
            (data / "LICENSE-APACHE-NIMA").write_text("idealo internet GmbH Apache License Version 2.0")
            (data / "NIMA-NOTICE.txt").write_text("idealo Apache AVA disabled")
            (data / "NIMA-PROVENANCE.json").write_text(json.dumps({
                "modelId":ID,"sourceRepository":"https://github.com/idealo/image-quality-assessment",
                "sourceRevision":SOURCE,"sourcePath":"models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5",
                "converter":"teststrip-nima-keras216-canonical-v1","buildRevision":source,"workflowRun":123,
            }))
            for target in ("linux-x86_64", "macos-arm64"):
                stage = root / target
                autobuild.stage_payload(ROOT, bins, stage, target, source, nima_data=data)
                self.assertFalse(list(stage.rglob("model.onnx")))
                # The optional model adds only its legal/provenance trio;
                # neither the current Cormorant licence nor any ordinary file is lost.
                normal_root = {"README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE",
                               "ATTRIBUTION.md", "OFL-Inter.txt", "OFL-NotoSerif.txt",
                               "OFL-CormorantGaramond.txt", "ICON-LICENSE.txt", "ALPHA.txt",
                               "BUILD-SOURCE.txt"}
                model_root = normal_root | set(autobuild.NIMA_LEGAL)
                if target == "linux-x86_64":
                    self.assertEqual({p.name for p in stage.iterdir()}, model_root | {"teststrip", "teststrip-cli"})
                else:
                    self.assertEqual({p.name for p in stage.iterdir()}, model_root | {"Teststrip.app"})
                    licenses = stage / "Teststrip.app/Contents/Resources/Licenses"
                    self.assertEqual({p.name for p in licenses.iterdir()}, model_root)
                for name in autobuild.NIMA_LEGAL:
                    self.assertTrue((stage / name).is_file())
                    if target == "macos-arm64":
                        self.assertTrue((stage / "Teststrip.app/Contents/Resources/Licenses" / name).is_file())
                self.assertIn("disabled until licence-acknowledged Enable", (stage / "ALPHA.txt").read_text())
            with self.assertRaises(ValueError):
                autobuild.stage_payload(ROOT, bins, root/"cli", "linux-x86_64", source, cli_only=True, nima_data=data)

    def test_embedded_native_smoke_requires_actual_proof_from_both_executables(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        from nima_pack.proof_gate import ID, RAW_BYTES, CASES
        import json
        proof = {"model_id":ID,"model_bytes":RAW_BYTES,"preprocess_revision":1,"count":4,
                 "rows":[{"name":n,"logit_max_error":0.00001,"distribution_max_error":0.000001,
                          "mean_error":0.00001,"dispersion_error":0.00001} for n in CASES]}
        # Pure command routing test, not evidence of a real model.
        app, cli = Path("/fixture/teststrip"), Path("/fixture/teststrip-cli")
        def reply(exe, flag, **kw):
            return SimpleNamespace(stdout=json.dumps(proof) if flag=="--aesthetic-self-test" else "0.24.0 help")
        with patch.object(autobuild, "run", side_effect=reply) as run:
            autobuild.smoke(app, cli, "linux-x86_64", "0.24.0", embedded_nima=True)
            self.assertEqual([c.args for c in run.call_args_list if c.args[-1]=="--aesthetic-self-test"],
                             [(app,"--aesthetic-self-test"),(cli,"--aesthetic-self-test")])
        proof["rows"][0]["logit_max_error"] = 0.2
        with patch.object(autobuild, "run", side_effect=reply), self.assertRaises(ValueError):
            autobuild.smoke(app, cli, "linux-x86_64", "0.24.0", embedded_nima=True)
