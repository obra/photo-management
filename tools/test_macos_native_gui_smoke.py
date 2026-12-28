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


def archive(path, mutate=None, version="0.24.0", embedded_nima=False):
    flavor = "alpha-nima" if embedded_nima else "alpha"
    root = f"teststrip-{version}-{flavor}-macos-arm64"
    allowed = smoke.FILES | smoke.NIMA_FILES if embedded_nima else smoke.FILES
    contents = {n: b"x" for n in allowed}
    if mutate == "missing-nima-notice":
        contents.pop("NIMA-NOTICE.txt")
    if mutate == "missing-cormorant-license":
        contents.pop("OFL-CormorantGaramond.txt")
    if mutate == "loose-model":
        contents["model.onnx"] = b"not an executable-embedded model"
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

    def test_only_explicit_embedded_owner_created_source_ref(self):
        with tempfile.TemporaryDirectory() as root:
            ref = f"refs/heads/dot/nima-embed-{SOURCE}-1234"
            env = dict(GITHUB_ACTIONS="true", GITHUB_REPOSITORY="obra/photo-management",
                       RUNNER_OS="macOS", RUNNER_ARCH="ARM64", RUNNER_ENVIRONMENT="github-hosted",
                       GITHUB_REF=ref, GITHUB_SHA=SOURCE, GITHUB_REF_TYPE="branch", GITHUB_ACTOR="obra",
                       GITHUB_TRIGGERING_ACTOR="obra", GITHUB_EVENT_NAME="create", RUNNER_TEMP=root,
                       GITHUB_WORKFLOW_REF="obra/photo-management/.github/workflows/aesthetic-embedded-native.yml@" + ref)
            self.assertEqual(smoke.runner_root(env, "darwin", "arm64", embedded_nima=True),
                             Path(root).resolve())
            with self.assertRaises(smoke.ProbeError):
                smoke.runner_root(env, "darwin", "arm64")
            for key, value in (
                ("GITHUB_SHA", "2" * 40),
                ("GITHUB_REF", f"refs/tags/dot/nima-embed-{SOURCE}-1234"),
                ("GITHUB_REF", f"refs/heads/dot/nima-qualify-{SOURCE}"),
                ("GITHUB_REF", f"refs/heads/dot/nima-embed-{SOURCE}-0"),
                ("GITHUB_REF", f"refs/heads/dot/nima-embed-{SOURCE}-01"),
                ("GITHUB_REF_TYPE", "tag"),
                ("GITHUB_ACTOR", "other"),
                ("GITHUB_TRIGGERING_ACTOR", "other"),
                ("GITHUB_EVENT_NAME", "push"),
                ("GITHUB_WORKFLOW_REF", "wrong"),
            ):
                with self.subTest(key=key, value=value), self.assertRaises(smoke.ProbeError):
                    smoke.runner_root({**env, key: value}, "darwin", "arm64", embedded_nima=True)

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

    def test_explicit_embedded_variant_requires_only_legal_additions(self):
        for mutation in (None, "missing-nima-notice", "missing-cormorant-license", "loose-model"):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as td:
                p = Path(td)
                a = p / "teststrip-0.24.0-alpha-nima-macos-arm64.tar.gz"
                archive(a, mutation, embedded_nima=True)
                out = p / "extract"
                out.mkdir()
                with self.assertRaises(smoke.ProbeError):
                    smoke.extract_bundle(a, out, SOURCE)
                if mutation is None:
                    bundle = smoke.extract_bundle(a, out, SOURCE, embedded_nima=True)
                    licenses = bundle / "Contents/Resources/Licenses"
                    self.assertTrue((licenses / "NIMA-NOTICE.txt").is_file())
                    self.assertTrue((licenses / "OFL-CormorantGaramond.txt").is_file())
                    self.assertTrue((bundle.parent / "OFL-CormorantGaramond.txt").is_file())
                else:
                    with self.assertRaises(smoke.ProbeError):
                        smoke.extract_bundle(a, out, SOURCE, embedded_nima=True)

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

    @staticmethod
    def toolbar_ax(include_sidebar=True):
        # Structured witness from one native AXWindow traversal. These are
        # test data, not fabricated runtime proof: nodeIndex is the traversal
        # position and ancestors are ordered root-to-parent.
        def node(index, role, title, ancestors):
            return {"nodeIndex": index, "role": role, "title": title,
                    "description": "", "help": "", "ancestorIndices": ancestors}
        buttons = [node(i + 2, "AXButton", name, [0, 1])
                   for i, name in enumerate(("Library", "Review", "Develop", "Archive"))]
        outside = [node(7, "AXRadioButton", "Library", [0, 6])] if include_sidebar else []
        return {
            "windowVended": True, "stillFrontmost": True, "truncated": False,
            "ambiguousAncestry": False, "incomplete": False, "axErrors": {},
            "foreignNodesRejected": 0, "nodeCount": 12,
            "menuLabels": ["Apple", "Teststrip", *sorted(smoke.MENU_NAMES)],
            "toolbars": [node(1, "AXToolbar", "Workspaces", [0]),
                         node(8, "AXToolbar", "Bottom bar", [0])],
            "workspaceButtons": buttons + outside, "outsideWorkspaceButtons": outside,
            "workspaceScope": {"toolbarIndices": [1], "inside": [2, 3, 4, 5],
                               "outside": [7] if include_sidebar else []}
        }

    def test_actual_ax_targets_must_be_unique_and_complete(self):
        ax = self.toolbar_ax(include_sidebar=False)
        self.assertTrue(smoke.valid_workspace(ax))
        for key, value in (
            ("windowVended", False), ("stillFrontmost", False),
            ("truncated", True), ("ambiguousAncestry", True),
            ("incomplete", True), ("axErrors", {"AXChildren:-25204": 1}),
            ("foreignNodesRejected", 1), ("menuLabels", []),
            ("menuLabels", sorted(smoke.MENU_NAMES) + ["File"]),
        ):
            with self.subTest(key=key, value=value):
                self.assertFalse(smoke.valid_workspace({**ax, key: value}))

    def test_matching_sidebar_label_is_allowed_only_with_structural_witness(self):
        ax = self.toolbar_ax()
        self.assertTrue(smoke.valid_workspace(ax), "sidebar RadioButton is not the workspace checkbox")
        self.assertFalse(smoke.valid_workspace({**ax, "workspaceScope": None}))
        self.assertFalse(smoke.valid_workspace({**ax, "outsideWorkspaceButtons": []}))
        # A captured report from the old whole-window helper contains only
        # flat matches and toolbar names: it cannot witness subtree ancestry.
        flat = [{"role": n["role"], "title": n["title"], "description": n["description"]}
                for n in ax["workspaceButtons"]]
        self.assertFalse(smoke.valid_workspace({**ax, "workspaceButtons": flat}))
        no_sidebar = self.toolbar_ax(include_sidebar=False)
        no_sidebar.pop("workspaceScope")
        self.assertFalse(smoke.valid_workspace(no_sidebar), "flat exact names alone don't prove toolbar scope")

    def test_duplicate_inside_toolbar_still_fails(self):
        ax = self.toolbar_ax()
        duplicate = {**ax["workspaceButtons"][0], "nodeIndex": 9}
        ax["workspaceButtons"].append(duplicate)
        ax["workspaceScope"]["inside"].append(9)
        self.assertFalse(smoke.valid_workspace(ax), "not merely label de-duplication")

    def test_absent_fake_or_ambiguous_workspaces_toolbar_fails(self):
        ax = self.toolbar_ax()
        self.assertFalse(smoke.valid_workspace({**ax, "toolbars": [ax["toolbars"][1]]}))
        wrong = {**ax["toolbars"][0], "role": "AXGroup"}
        self.assertFalse(smoke.valid_workspace({**ax, "toolbars": [wrong, ax["toolbars"][1]]}))
        duplicate = {**ax["toolbars"][0], "nodeIndex": 9}
        self.assertFalse(smoke.valid_workspace({**ax, "toolbars": ax["toolbars"] + [duplicate]}))
        wrong_name = {**ax["toolbars"][0], "title": "Workspaces (other)"}
        self.assertFalse(smoke.valid_workspace({**ax, "toolbars": [wrong_name, ax["toolbars"][1]]}))

    def test_scope_must_partition_actual_matches_by_unique_ancestry(self):
        for mutation in ("outside_as_inside", "omit_outside", "wrong_toolbar",
                         "duplicate_index", "ambiguous_label", "outside_falsely_claimed"):
            ax = self.toolbar_ax()
            with self.subTest(mutation=mutation):
                if mutation == "outside_as_inside":
                    ax["workspaceScope"] = {"toolbarIndices": [1], "inside": [2, 3, 4, 7], "outside": [5]}
                elif mutation == "omit_outside":
                    ax["workspaceScope"]["outside"] = []
                elif mutation == "wrong_toolbar":
                    ax["workspaceScope"]["toolbarIndices"] = [8]
                elif mutation == "duplicate_index":
                    ax["workspaceButtons"][-1]["nodeIndex"] = 2
                elif mutation == "ambiguous_label":
                    ax["workspaceButtons"][0]["description"] = "Review"
                else:
                    ax["workspaceButtons"][-1]["ancestorIndices"] = [0, 1]
                self.assertFalse(smoke.valid_workspace(ax))

    def test_swift_ax_tree_and_press_use_the_same_real_workspace_subtree(self):
        source = Path(smoke.__file__).with_name("macos_gui_probe.swift").read_text()
        ax = source.split('case "ax":', 1)[1].split('case "press":', 1)[0]
        press = source.split('case "press":', 1)[1].split('case "key":', 1)[0]
        self.assertIn("parentIndex", source)
        self.assertIn("ancestorIndices", source)
        self.assertIn("outsideWorkspaceButtons", ax)
        self.assertIn("let scope = workspaceScope(t.nodes)", ax)
        self.assertIn("let scope = workspaceScope(t.nodes)", press)
        self.assertIn("scope.inside", press)
        self.assertIn("scope.toolbarIndices.count == 1", press)
        self.assertNotIn("let matches = t.nodes.filter", press)
        self.assertIn("AXUIElementPerformAction", press)
        self.assertIn("actualOwner == pid", press)
        self.assertIn("exactProcess() != nil", press)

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
