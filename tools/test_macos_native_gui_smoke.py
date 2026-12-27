"""Linux-safe pure tests of package safety and explicit result classification."""
import io
import os
from pathlib import Path
import plistlib
import struct
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch

import macos_native_gui_smoke as smoke

SOURCE = "1" * 40
ROOT = "teststrip-0.24.0-alpha-macos-arm64"


def archive(path, mutate=None, version="0.24.0"):
    root = f"teststrip-{version}-alpha-macos-arm64"
    contents = {n: b"x" for n in smoke.FILES}
    contents["BUILD-SOURCE.txt"] = f"{SOURCE}\nmacos-arm64\n".encode()
    contents[f"{smoke.CONTENTS}/Resources/Licenses/BUILD-SOURCE.txt"] = contents["BUILD-SOURCE.txt"]
    contents[f"{smoke.CONTENTS}/Info.plist"] = plistlib.dumps({
        "CFBundleIdentifier": "org.teststrip.Teststrip", "CFBundleExecutable": "Teststrip",
        "CFBundleShortVersionString": version.split("-")[0], "CFBundleVersion": version.split("-")[0],
        "TeststripVersion": version, "TeststripBuildCommit": SOURCE,
    })
    for name in smoke.EXECUTABLES:
        contents[name] = struct.pack("<Iii", 0xFEEDFACF, 0x0100000C, 0)
    if mutate == "manifest":
        contents["BUILD-SOURCE.txt"] = b"wrong\nmacos-arm64\n"
    with tarfile.open(path, "w:gz") as t:
        for n in sorted(smoke.DIRECTORIES):
            member = tarfile.TarInfo(root + ("/" + n if n else ""))
            member.type = tarfile.DIRTYPE
            member.mode = 0o755
            t.addfile(member)
        for n, data in sorted(contents.items()):
            member = tarfile.TarInfo(f"{root}/{n}")
            member.mode = 0o755 if n in smoke.EXECUTABLES else 0o644
            member.size = len(data)
            if mutate == "symlink" and n == "README.md":
                member.type = tarfile.SYMTYPE
                member.linkname = "/outside"
                member.size = 0
                t.addfile(member)
            else:
                t.addfile(member, io.BytesIO(data))
        if mutate == "traversal":
            member = tarfile.TarInfo(f"{root}/../escape")
            member.size = 1
            t.addfile(member, io.BytesIO(b"x"))
        if mutate == "duplicate":
            member = tarfile.TarInfo(f"{root}/README.md")
            member.size = 1
            t.addfile(member, io.BytesIO(b"x"))


class SmokeTests(unittest.TestCase):
    def test_only_ci_apple_silicon(self):
        with tempfile.TemporaryDirectory() as root:
            env = dict(GITHUB_ACTIONS="true", GITHUB_REPOSITORY="obra/photo-management",
                       RUNNER_OS="macOS", RUNNER_ARCH="ARM64", RUNNER_ENVIRONMENT="github-hosted",
                       GITHUB_REF="refs/heads/main", GITHUB_EVENT_NAME="push", RUNNER_TEMP=root)
            self.assertEqual(smoke.runner_root(env, "darwin", "arm64"), Path(root).resolve())
            for system, machine, settings in (
                ("linux", "aarch64", env),
                ("darwin", "x86_64", env),
                ("darwin", "arm64", {**env, "GITHUB_ACTIONS": "false"}),
                ("darwin", "arm64", {**env, "GITHUB_REPOSITORY": "wrong/photo-management"}),
                ("darwin", "arm64", {**env, "RUNNER_ENVIRONMENT": "self-hosted"}),
                ("darwin", "arm64", {**env, "GITHUB_EVENT_NAME": "pull_request"}),
                ("darwin", "arm64", {**env, "GITHUB_REF": "refs/heads/other"}),
            ):
                with self.assertRaises(smoke.ProbeError):
                    smoke.runner_root(settings, system, machine)

    def test_exact_safe_package(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td)
            a = p / (ROOT + ".tar.gz")
            archive(a)
            out = p / "extract"
            out.mkdir()
            bundle = smoke.extract_bundle(a, out, SOURCE)
            self.assertEqual(bundle, out / ROOT / "Teststrip.app")
            self.assertEqual((bundle / "Contents/MacOS/Teststrip").stat().st_mode & 0o777, 0o755)

    def test_prerelease_plist_short_version_and_full_source(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td)
            version = "0.24.0-rc.1"
            a = p / f"teststrip-{version}-alpha-macos-arm64.tar.gz"
            archive(a, version=version)
            out = p / "extract"
            out.mkdir()
            self.assertTrue(smoke.extract_bundle(a, out, SOURCE).is_dir())

    def test_package_refuses_link_duplicate_escape_and_wrong_manifest(self):
        for mutation in ("symlink", "traversal", "duplicate", "manifest"):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as td:
                p = Path(td)
                a = p / (ROOT + ".tar.gz")
                archive(a, mutation)
                out = p / "extract"
                out.mkdir()
                with self.assertRaises(smoke.ProbeError):
                    smoke.extract_bundle(a, out, SOURCE)
                self.assertFalse((out / "escape").exists())

    def test_actual_ax_targets_must_be_unique_and_complete(self):
        ax = {"windowVended": True, "stillFrontmost": True, "truncated": False,
              "menuLabels": sorted(smoke.MENU_NAMES),
              "workspaceButtons": [{"role": "AXButton", "title": n} for n in smoke.NAMES]}
        self.assertTrue(smoke.valid_workspace(ax))
        self.assertFalse(smoke.valid_workspace({**ax, "stillFrontmost": False}))
        self.assertFalse(smoke.valid_workspace({**ax, "truncated": True}))
        self.assertFalse(smoke.valid_workspace({**ax, "incomplete": True, "axErrors": {"AXChildren:-25204": 1}}))
        self.assertFalse(smoke.valid_workspace({**ax, "menuLabels": []}))
        self.assertFalse(smoke.valid_workspace({**ax, "workspaceButtons": ax["workspaceButtons"] + [ax["workspaceButtons"][0]]}))

    def test_status_never_equates_blocked_with_pass(self):
        checks = {"window": {"status": "PASS"}, "ax": {"status": "NOT_RUN"}}
        self.assertEqual(smoke.outcome(checks), "BLOCKED")
        checks["ax"] = {"status": "BLOCKED"}
        self.assertEqual(smoke.outcome(checks), "BLOCKED")
        checks["ax"] = {"status": "FAIL"}
        self.assertEqual(smoke.outcome(checks), "FAIL")
        checks["ax"] = {"status": "PASS"}
        self.assertEqual(smoke.outcome(checks), "PASS")

    def test_lsof_endpoint_requires_exact_owner_and_reverse_tuple(self):
        endpoint = "127.0.0.1:7980->127.0.0.1:51000"
        self.assertTrue(smoke.lsof_has_endpoint(f"p123\nn{endpoint}\n", 123, endpoint))
        self.assertFalse(smoke.lsof_has_endpoint(f"p124\nn{endpoint}\n", 123, endpoint))
        self.assertFalse(smoke.lsof_has_endpoint(f"p123\nn{endpoint}0\n", 123, endpoint))
        self.assertFalse(smoke.lsof_has_endpoint(f"p123\nn{endpoint}\nn{endpoint}\n", 123, endpoint))
        self.assertFalse(smoke.lsof_has_endpoint("p123\nn127.0.0.1:51000->127.0.0.1:7980\n", 123, endpoint))

    def fake_connection(self):
        child = Mock(pid=123)
        child.poll.return_value = None
        sock = Mock()
        sock.getsockname.return_value = ("127.0.0.1", 51000)
        sock.getpeername.return_value = ("127.0.0.1", 7980)
        return child, sock

    def one_poll(self, fn, accept, seconds, description):
        value = fn()
        smoke.require(accept(value), description)
        return value

    def test_pinned_connection_rechecks_before_every_request_and_never_reconnects(self):
        child, sock = self.fake_connection()
        sock.makefile.return_value.readline.return_value = b'{"id":1,"ok":true,"result":{"view":"grid"}}\n'
        with patch.object(smoke.socket, "create_connection", return_value=sock) as connect, \
             patch.object(smoke, "exact_endpoint", side_effect=[True, True, True, False]) as owner, \
             patch.object(smoke, "wait_for", side_effect=self.one_poll):
            client = smoke.ControlConnection(child, 7980)
            self.assertEqual(client.request("ui.inspect"), {"view": "grid"})
            self.assertEqual(owner.call_args_list[0].args[2:], ("LISTEN", "127.0.0.1:7980"))
            for call in owner.call_args_list[1:]:
                self.assertEqual(call.args[2:], ("ESTABLISHED", "127.0.0.1:7980->127.0.0.1:51000"))
            with self.assertRaises(smoke.ProbeError):
                client.request("app.quit")
            self.assertTrue(client.broken)
            self.assertEqual(sock.sendall.call_count, 1)
            with self.assertRaises(smoke.ProbeError):
                client.request("app.quit")
            connect.assert_called_once()
            self.assertEqual(sock.sendall.call_count, 1)

    def test_uncertain_reply_closes_socket_and_never_replays(self):
        child, sock = self.fake_connection()
        sock.makefile.return_value.readline.side_effect = TimeoutError("uncertain response")
        with patch.object(smoke.socket, "create_connection", return_value=sock) as connect, \
             patch.object(smoke, "exact_endpoint", return_value=True), \
             patch.object(smoke, "wait_for", side_effect=self.one_poll):
            client = smoke.ControlConnection(child, 7980)
            with self.assertRaises(TimeoutError):
                client.request("ui.clickWidget", {"id": "button:welcomeSkip"})
            with self.assertRaises(smoke.ProbeError):
                client.request("app.quit")
            self.assertTrue(client.broken)
            connect.assert_called_once()
            self.assertEqual(sock.sendall.call_count, 1)

    def test_swift_native_keys_are_pid_targeted_not_global_hid(self):
        source = Path(smoke.__file__).with_name("macos_gui_probe.swift").read_text()
        self.assertIn("down.postToPid(pid)", source)
        self.assertIn("up.postToPid(pid)", source)
        self.assertNotIn(".cghidEventTap", source)
        self.assertNotIn(".post(tap:", source)
        self.assertIn("AXUIElementGetPid", source)
        self.assertIn("guard owner == pid", source)
        self.assertIn("case .attributeUnsupported, .noValue", source)
        self.assertIn("errors[name +", source)
        self.assertIn("current.executableURL?.resolvingSymlinksInPath().path == expected", source)

    def test_capture_requires_positive_issue_marker_and_no_fallback(self):
        self.assertEqual(smoke.screenshot_provenance("unrelated debug log")[0], "BLOCKED")
        self.assertEqual(smoke.screenshot_provenance("ui.screenshot 42: issued at ROOT, 10 bytes reserved")[0], "PASS")
        self.assertEqual(smoke.screenshot_provenance("ui.screenshot 42: issued at ROOT, 10 bytes reserved\nrendering headlessly")[0], "FAIL")

    def test_png_header(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "fixture.png"
            path.write_bytes(b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR" + struct.pack(">II", 1280, 800))
            self.assertEqual(smoke.png_size(path), (1280, 800))
            path.write_bytes(b"not png")
            with self.assertRaises(smoke.ProbeError):
                smoke.png_size(path)


if __name__ == "__main__":
    unittest.main()
