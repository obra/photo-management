#!/usr/bin/env python3
"""Optional native-window/AX smoke for an already staged macOS CI artifact.

Intentionally CI-only. No persistent library, OS privacy changes, or production
data. Direct bundled executable launch is not a Finder/notarization test.
See report.json: native window, AX and native input evidence are independent.
"""
from __future__ import annotations

import argparse
import errno
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import tarfile
import tempfile
import time

from nima_pack.request import resolve_run_id

LEGAL = {
    "ALPHA.txt", "ATTRIBUTION.md", "BUILD-SOURCE.txt", "ICON-LICENSE.txt",
    "LICENSE-APACHE", "LICENSE-MIT", "NOTICE", "OFL-Inter.txt", "OFL-NotoSerif.txt", "OFL-CormorantGaramond.txt", "README.md",
}
CONTENTS = "Teststrip.app/Contents"
EXECUTABLES = {f"{CONTENTS}/MacOS/Teststrip", f"{CONTENTS}/MacOS/teststrip-cli"}
FILES = LEGAL | EXECUTABLES | {f"{CONTENTS}/Resources/Licenses/{v}" for v in LEGAL} | {
    f"{CONTENTS}/Info.plist", f"{CONTENTS}/PkgInfo", f"{CONTENTS}/Resources/Teststrip.icns",
    f"{CONTENTS}/_CodeSignature/CodeResources",
}
DIRECTORIES = {"", "Teststrip.app", CONTENTS, *(f"{CONTENTS}/{v}" for v in (
    "MacOS", "Resources", "Resources/Licenses", "_CodeSignature",
))}
CHECKS = ("package", "preflight", "window", "control_channel", "native_frame", "ax_tree", "ax_press",
          "native_keys", "quit")
NAMES = {"Library", "Review", "Develop", "Archive"}
MENU_NAMES = {"File", "Edit", "View", "Photo", "Window", "Help"}


class ProbeError(Exception):
    """A bounded probe failed; no automatic retries of an uncertain action."""


def require(condition, message):
    if not condition:
        raise ProbeError(message)


def within(path: Path, root: Path) -> bool:
    return path.resolve().is_relative_to(root.resolve())


def runner_root(environ: dict[str, str], system: str, machine: str, *, embedded_nima=False) -> Path:
    """Fail closed outside the authorized standard Apple Silicon CI job."""
    require(system == "darwin" and machine == "arm64", "requires native macOS arm64")
    require(environ.get("GITHUB_ACTIONS") == "true" and environ.get("GITHUB_REPOSITORY") == "obra/photo-management",
            "runs only in the repository's GitHub Actions job")
    require(environ.get("RUNNER_OS") == "macOS" and environ.get("RUNNER_ARCH") == "ARM64"
            and environ.get("RUNNER_ENVIRONMENT") == "github-hosted", "requires standard GitHub-hosted macOS runner")
    ordinary = (environ.get("GITHUB_EVENT_NAME") in ("push", "workflow_dispatch")
                and environ.get("GITHUB_REF") == "refs/heads/main")
    explicit_ref = False
    if embedded_nima and environ.get("GITHUB_EVENT_NAME") == "create":
        expected_workflow = ("obra/photo-management/.github/workflows/aesthetic-embedded-native.yml@"
                             + environ.get("GITHUB_REF", ""))
        if environ.get("GITHUB_WORKFLOW_REF") == expected_workflow:
            try:
                resolve_run_id(environ, "")
                explicit_ref = True
            except ValueError:
                pass
    require(ordinary or explicit_ref, "only trusted main push/dispatch or explicit embedded request")
    require(bool(environ.get("RUNNER_TEMP")), "missing RUNNER_TEMP")
    root = Path(environ["RUNNER_TEMP"]).resolve(strict=True)
    require(root.is_dir() and root != Path.home() and root != Path("/"), "invalid runner temporary directory")
    return root


NIMA_LEGAL = {"LICENSE-APACHE-NIMA", "NIMA-NOTICE.txt", "NIMA-PROVENANCE.json"}
NIMA_FILES = NIMA_LEGAL | {f"{CONTENTS}/Resources/Licenses/{v}" for v in NIMA_LEGAL}


def extract_bundle(archive: Path, dest: Path, source: str, *, embedded_nima=False) -> Path:
    """Strict portable alpha allowlist; extract regular files manually, no links."""
    require(re.fullmatch(r"[0-9a-f]{40}", source) is not None, "invalid exact source identity")
    flavor = "alpha-nima" if embedded_nima else "alpha"
    match = re.fullmatch(rf"teststrip-([0-9A-Za-z][0-9A-Za-z.\-]*)-{flavor}-macos-arm64\.tar\.gz", archive.name)
    require(match is not None, "unexpected macOS package filename")
    root = archive.name.removesuffix(".tar.gz")
    version = match.group(1)
    require(archive.is_file() and not archive.is_symlink(), "not a regular package")
    require(archive.stat().st_size <= 250_000_000, "oversize input")
    require(dest.is_dir() and not any(dest.iterdir()), "extraction directory not empty")
    with tarfile.open(archive, "r:gz") as tar:
        members = tar.getmembers()
        names = {m.name for m in members}
        files = FILES | NIMA_FILES if embedded_nima else FILES
        expected_files = {f"{root}/{v}" for v in files}
        expected_dirs = {root if not v else f"{root}/{v}" for v in DIRECTORIES}
        require(len(names) == len(members) and names == expected_files | expected_dirs, "unexpected or duplicate archive members")
        require(all((m.isfile() if m.name in expected_files else m.isdir()) for m in members), "nonregular archive member")
        require(sum(m.size for m in members) <= 600_000_000, "oversize uncompressed package")
        for m in members:
            if m.isdir():
                require(m.mode == 0o755, "unexpected directory mode")
                (dest / m.name).mkdir(parents=True, exist_ok=True)
            else:
                name = m.name.removeprefix(root + "/")
                require(m.size > 0 and m.mode == (0o755 if name in EXECUTABLES else 0o644), f"unexpected mode/size: {name}")
                path = dest / m.name
                path.parent.mkdir(parents=True, exist_ok=True)
                stream = tar.extractfile(m)
                require(stream is not None, "archive file unreadable")
                with stream, path.open("xb") as f:
                    shutil.copyfileobj(stream, f)
                path.chmod(m.mode)
    extracted = dest / root
    manifest = f"{source}\nmacos-arm64\n"
    require((extracted / "BUILD-SOURCE.txt").read_text() == manifest, "wrong root build manifest")
    require((extracted / CONTENTS / "Resources/Licenses/BUILD-SOURCE.txt").read_text() == manifest, "wrong bundle build manifest")
    info = plistlib.loads((extracted / CONTENTS / "Info.plist").read_bytes())
    require(info.get("CFBundleIdentifier") == "org.teststrip.Teststrip"
            and info.get("CFBundleExecutable") == "Teststrip"
            and info.get("CFBundleShortVersionString") == version.split("-")[0]
            and info.get("CFBundleVersion") == version.split("-")[0]
            and info.get("TeststripVersion") == version
            and info.get("TeststripBuildCommit") == source, "unexpected bundle metadata")
    for name in EXECUTABLES:
        with (extracted / name).open("rb") as f:
            head = f.read(12)
        require(len(head) == 12 and struct.unpack("<Iii", head)[:2] == (0xFEEDFACF, 0x0100000C),
                f"not ARM64 thin Mach-O64: {name}")
    return extracted / "Teststrip.app"


def png_size(path: Path) -> tuple[int, int]:
    with path.open("rb") as f:
        head = f.read(24)
    require(len(head) == 24 and head[:8] == b"\x89PNG\r\n\x1a\n" and head[12:16] == b"IHDR", "invalid PNG header")
    w, h = struct.unpack(">II", head[16:24])
    require(0 < w <= 16384 and 0 < h <= 16384, "invalid PNG dimensions")
    return w, h


def screenshot_provenance(logs: str) -> tuple[str, str]:
    """Positive native compositor issue marker required; absence is not proof."""
    if "rendering headlessly" in logs.lower():
        return "FAIL", "app capture fell back to headless"
    if not re.search(r"ui\.screenshot\s+[^\r\n:]+:\s+issued at", logs):
        return "BLOCKED", "no positive native compositor issue marker in captured debug log"
    return "PASS", "native compositor issue marker and no headless fallback"

def ax_node_indices(node: dict, count: int) -> tuple[int, list[int]] | None:
    """Validate actual traversal positions and an ordered root-to-parent path."""
    if not isinstance(node, dict):
        return None
    index, ancestors = node.get("nodeIndex"), node.get("ancestorIndices")
    if type(index) is not int or not 0 <= index < count or not isinstance(ancestors, list):
        return None
    if any(type(a) is not int or not 0 <= a < index for a in ancestors):
        return None
    if ancestors != sorted(set(ancestors)) or (index > 0 and (not ancestors or ancestors[0] != 0)):
        return None
    return index, ancestors


def valid_workspace(ax: dict) -> bool:
    if (ax.get("windowVended") is not True or ax.get("stillFrontmost") is not True
            or ax.get("truncated") is not False or ax.get("incomplete") is not False
            or ax.get("ambiguousAncestry") is not False
            or ax.get("axErrors") != {} or ax.get("foreignNodesRejected") != 0):
        return False
    count = ax.get("nodeCount")
    scope, toolbars, buttons = ax.get("workspaceScope"), ax.get("toolbars"), ax.get("workspaceButtons")
    if type(count) is not int or not 0 < count <= 700 or not isinstance(scope, dict):
        return False
    if not isinstance(toolbars, list) or not isinstance(buttons, list):
        return False

    # The helper reports the unique real toolbar candidate alongside actual
    # traversal indices. Old flat labels (even a list of four exact names)
    # cannot prove scope. Never invent a toolbar or de-duplicate by title.
    indices = set()
    candidates = []
    for toolbar in toolbars:
        path = ax_node_indices(toolbar, count)
        if path is None or toolbar.get("role") != "AXToolbar" or path[0] in indices:
            return False
        indices.add(path[0])
        if "Workspaces" in (toolbar.get("title"), toolbar.get("description")):
            candidates.append(path)
    if len(candidates) != 1:
        return False
    toolbar, toolbar_path = candidates[0]
    if scope.get("toolbarIndices") != [toolbar]:
        return False

    matched, inside, outside = [], [], []
    outside_nodes = []
    for node in buttons:
        path = ax_node_indices(node, count)
        if path is None or path[0] in indices or node.get("role") not in {"AXButton", "AXCheckBox", "AXRadioButton"}:
            return False
        index, ancestors = path
        indices.add(index)
        labels = {n for n in (node.get("title"), node.get("description")) if isinstance(n, str)} & NAMES
        if not labels:
            return False
        if toolbar not in ancestors:
            outside.append(index)  # diagnostic; not an input target
            outside_nodes.append(node)
            continue
        if ancestors[:ancestors.index(toolbar)] != toolbar_path or len(labels) != 1:
            return False
        inside.append(index)
        matched.extend(labels)

    # The structured scope must account for every actual matching node and
    # agree with ancestry. Duplicate names inside are still a hard failure.
    if (scope.get("inside") != inside or scope.get("outside") != outside
            or ax.get("outsideWorkspaceButtons") != outside_nodes):
        return False
    menu = ax.get("menuLabels")
    return (sorted(matched) == sorted(NAMES) and isinstance(menu, list)
            and all(menu.count(name) == 1 for name in MENU_NAMES))


def outcome(checks: dict) -> str:
    states = {v["status"] for v in checks.values()}
    return "FAIL" if "FAIL" in states else ("BLOCKED" if "BLOCKED" in states or "NOT_RUN" in states else "PASS")


class Report:
    def __init__(self, out: Path, source: str):
        self.out = out
        self.value = {"source": source, "platform": "macos-arm64", "run": os.environ.get("GITHUB_RUN_ID"),
                      "runnerImage": os.environ.get("ImageOS"), "runnerImageVersion": os.environ.get("ImageVersion"),
                      "launch": "direct extracted bundle executable --memory, no Finder/LaunchServices claim",
                      "scope": "native window and app-capture/AX/menu-tree/PID-targeted OS key smoke; no persistent catalog, global HID, OS screenshot or native menu action",
                      "checks": {k: {"status": "NOT_RUN"} for k in CHECKS}}
        self.save()

    def set(self, k, status, detail=None):
        self.value["checks"][k] = {"status": status, "detail": detail}
        self.save()

    def save(self):
        self.value["result"] = outcome(self.value["checks"])
        tmp = self.out / "report.tmp"
        tmp.write_text(json.dumps(self.value, indent=2) + "\n")
        tmp.replace(self.out / "report.json")


def helper(path: Path, *args) -> dict:
    proc = subprocess.run([str(path), *map(str, args)], capture_output=True, text=True, timeout=15)
    require(proc.returncode == 0, f"probe helper failed: {args[0]} (exit {proc.returncode})")
    value = json.loads(proc.stdout)
    require(isinstance(value, dict), "nonobject probe response")
    return value


def wait_for(fn, accept, seconds, description):
    deadline = time.monotonic() + seconds
    last = None
    while time.monotonic() < deadline:
        last = fn()
        if accept(last):
            return last
        time.sleep(0.4)
    raise ProbeError(f"timed out: {description}")


def lsof_has_endpoint(output: str, pid: int, endpoint: str) -> bool:
    """Parse exact field output; never substring-match another socket or PID."""
    owner = None
    matches = 0
    for line in output.splitlines():
        if line.startswith("p"):
            try:
                owner = int(line[1:])
            except ValueError:
                owner = None
        elif line.startswith("n") and owner == pid and line[1:] == endpoint:
            matches += 1
    return matches == 1


def exact_endpoint(child, port: int, state: str, endpoint: str) -> bool:
    if child.poll() is not None:
        return False
    result = subprocess.run(["/usr/sbin/lsof", "-nP", "-a", "-p", str(child.pid), f"-iTCP:{port}",
                             f"-sTCP:{state}", "-Fn"], capture_output=True, text=True, timeout=2)
    return child.poll() is None and result.returncode == 0 and lsof_has_endpoint(result.stdout, child.pid, endpoint)


class ControlConnection:
    """One pinned connection. A lost, uncertain or unowned connection never reconnects."""
    def __init__(self, child, port: int):
        self.child, self.port = child, port
        self.socket = None
        self.reader = None
        self.broken = False
        self.request_id = 0
        try:
            # Parent already waited for exact owner listener, recheck before
            # connecting. An attacker winning a port race receives no commands:
            # verify the exact reverse ESTABLISHED tuple before the first send.
            require(exact_endpoint(child, port, "LISTEN", f"127.0.0.1:{port}"), "listener not owned by exact child")
            self.socket = socket.create_connection(("127.0.0.1", port), timeout=2)
            local = self.socket.getsockname()
            peer = self.socket.getpeername()
            require(local[0] == "127.0.0.1" and peer == ("127.0.0.1", port), "unexpected control socket endpoints")
            self.endpoint = f"127.0.0.1:{port}->127.0.0.1:{local[1]}"
            self.reader = self.socket.makefile("rb")
            self.verify()
        except BaseException:
            self.close()
            raise

    def close(self):
        self.broken = True
        if self.reader is not None:
            self.reader.close()
            self.reader = None
        if self.socket is not None:
            self.socket.close()
            self.socket = None

    def verify(self):
        try:
            require(not self.broken and self.child.poll() is None and self.socket is not None,
                    "control connection is already closed or exact child exited")
            wait_for(lambda: exact_endpoint(self.child, self.port, "ESTABLISHED", self.endpoint),
                     bool, 3, "exact child established loopback tuple")
            require(self.child.poll() is None, "exact child exited before request")
        except BaseException:
            self.close()
            raise

    def request(self, method: str, params=None, timeout=12):
        self.verify()
        self.request_id += 1
        try:
            self.socket.settimeout(timeout)
            self.socket.sendall(json.dumps({"id": self.request_id, "method": method, "params": params or {}}).encode() + b"\n")
            row = json.loads(self.reader.readline(4 * 1024 * 1024))
            require(row.get("id") == self.request_id and row.get("ok") is True, f"control request refused: {method}")
            return row.get("result")
        except BaseException:
            # Never continue or replay on a timed-out/malformed/uncertain reply.
            self.close()
            raise


def app_view(client):
    info = client.request("ui.inspect")
    return {"view": info.get("ui", {}).get("view"), "notice": info.get("noticeHeading"),
            "active": info.get("active"), "canvas": info.get("canvasRect")}


def launch_env(scratch: Path) -> dict[str, str]:
    # Never inherit a library, model, or settings override.
    env = {k: os.environ[k] for k in ("PATH", "LANG", "LC_ALL", "LC_CTYPE", "USER", "LOGNAME", "SHELL", "TZ", "__CF_USER_TEXT_ENCODING") if k in os.environ}
    for sub in ("home", "config", "cache", "data", "tmp"):
        (scratch / sub).mkdir(mode=0o700)
    env.update(HOME=str(scratch / "home"), TESTSTRIP_CONFIG_DIR=str(scratch / "config"),
               XDG_CONFIG_HOME=str(scratch / "config"), XDG_CACHE_HOME=str(scratch / "cache"),
               XDG_DATA_HOME=str(scratch / "data"), TMPDIR=str(scratch / "tmp"),
               LIGHTCRAFT_GPU="0", RAYON_NUM_THREADS="2",
               RUST_LOG="warn,lightcraft*=info,lightcraft_ui_egui::app::screenshot=debug")
    return env


def observed_window(probe, pid, executable):
    info = helper(probe, "observe", pid, executable)
    if info.get("alive"):
        require(info.get("pid") == pid and info.get("executable") in (None, str(executable.resolve())), "unexpected native process identity")
    return info


def console_locked() -> bool | None:
    """Independent hint; failure to obtain it is not proof of an unlocked screen."""
    try:
        p = subprocess.run(["/usr/sbin/ioreg", "-n", "Root", "-d1", "-a"], capture_output=True, timeout=5)
        if p.returncode != 0:
            return None
        tree = plistlib.loads(p.stdout)
        def walk(x):
            if isinstance(x, dict):
                if isinstance(x.get("IOConsoleLocked"), bool):
                    yield x["IOConsoleLocked"]
                for val in x.values():
                    yield from walk(val)
            elif isinstance(x, list):
                for val in x:
                    yield from walk(val)
        found = list(walk(tree))
        return any(found) if found else None
    except (OSError, ValueError, subprocess.TimeoutExpired, plistlib.InvalidFileException):
        return None


def run_probe(args, report: Report, scratch: Path):
    child = None
    port = None
    client = None
    stage = "package"
    try:
        unpack = scratch / "unpack"
        unpack.mkdir()
        bundle = extract_bundle(args.archive, unpack, args.source, embedded_nima=getattr(args, "embedded_nima", False))
        exe = (bundle / "Contents/MacOS/Teststrip").resolve()
        report.set("package", "PASS", {"bundle": bundle.name, "files": len(FILES | NIMA_FILES) if getattr(args, "embedded_nima", False) else len(FILES), "source": args.source})
        stage = "preflight"
        probe = scratch / "probe"
        compile_result = subprocess.run(["/usr/bin/xcrun", "swiftc", str(Path(__file__).with_name("macos_gui_probe.swift")),
                                         "-o", str(probe)], capture_output=True, text=True, timeout=45)
        (report.out / "helper-compile.log").write_text(compile_result.stderr[-16000:])
        require(compile_result.returncode == 0, "Swift preflight helper did not compile")
        pre = helper(probe, "preflight")
        pre["ioConsoleLocked"] = console_locked()
        if not pre.get("guiSession") or not pre.get("windowServer") or not pre.get("displayActive") or pre.get("onConsole") is False or pre.get("locked") is True or pre.get("ioConsoleLocked") is True:
            report.set("preflight", "BLOCKED", pre)
            return
        report.set("preflight", "PASS", pre)
        stage = "window"
        env = launch_env(scratch)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        # stdout/stderr are captured directly, not by a background shell or
        # LaunchServices. A new exact child PID owns the only permitted target.
        with (report.out / "app.stdout.log").open("wb") as stdout, (report.out / "app.stderr.log").open("wb") as stderr:
            try:
                child = subprocess.Popen([str(exe), "--memory", "--control", str(port)], cwd=scratch, env=env,
                                         stdout=stdout, stderr=stderr)
            except OSError as e:
                if e.errno in (errno.EACCES, errno.EPERM):
                    report.set("window", "BLOCKED", f"OS execution refused ({e.errno}); no security bypass attempted")
                    return
                raise
            def window():
                require(child.poll() is None, f"native executable exited: {child.returncode}")
                return observed_window(probe, child.pid, exe)
            info = wait_for(window, lambda v: v.get("alive") and v.get("executable") == str(exe) and v.get("windows"), 30, "PID-owned on-screen window")
            report.set("window", "PASS", {"pid": child.pid, "windows": info["windows"]})
            # Don't talk to an unrelated listener if the ephemeral port raced.
            stage = "control_channel"
            wait_for(lambda: exact_endpoint(child, port, "LISTEN", f"127.0.0.1:{port}"),
                     bool, 15, "exact child loopback listener")
            client = ControlConnection(child, port)
            client.request("ui.inspect")
            report.set("control_channel", "PASS", "one pinned loopback connection, exact child reverse ESTABLISHED tuple rechecked before every request")
            stage = "native_frame"
            skipped_tour = False
            def library_ready():
                nonlocal skipped_tour
                widgets = {v["id"] for v in client.request("ui.widgets")}
                # First-run tour dismissal is explicitly synthetic setup,
                # not an AX/native-input claim. It may appear a frame late.
                if "button:welcomeSkip" in widgets and not skipped_tour:
                    skipped_tour = True  # Never replay even if reply is lost.
                    client.request("ui.clickWidget", {"id": "button:welcomeSkip"})
                    report.value["setup"] = "dismissed first-run tour using in-process control"
                view = app_view(client)
                view["readyWidgets"] = "button:welcomeSkip" not in widgets and {"lens:grid", "lens:cull", "workspace:develop", "archive:open"} <= widgets
                return view
            initial = wait_for(library_ready,
                               lambda v: v["view"] in ("photoGrid", "squareGrid") and v["canvas"] and not v["notice"] and v["readyWidgets"],
                               20, "fresh Library native canvas and actual controls")
            screenshot = report.out / "native-frame.png"
            captured = client.request("ui.screenshot", {"path": str(screenshot), "headless": False}, timeout=25)
            dims = png_size(screenshot)
            require(dims == (captured.get("width"), captured.get("height")), "screenshot dimensions disagree with response")
            logs = "\n".join((report.out / name).read_text(errors="replace") for name in ("app.stderr.log", "app.stdout.log"))
            capture_status, evidence = screenshot_provenance(logs)
            require(bool(window().get("windows")), "no on-screen window after capture")
            report.set("native_frame", capture_status, {"png": dims, "view": initial["view"],
                        "evidence": evidence, "kind": "app capture, not OS window capture"})
            # A missing debug marker or CPU fallback cannot qualify a native
            # capture, but independent real AX/OS-key probes may still be safe.
            # First phase does not attempt an OS screenshot; screen permission
            # is logged only. The OS window + app frame are separate evidence.
            stage = "ax_tree"
            if not pre.get("axTrusted"):
                report.set("ax_tree", "BLOCKED", "Accessibility trust unavailable")
                report.set("ax_press", "BLOCKED", "Accessibility trust unavailable")
                report.set("native_keys", "BLOCKED", "Accessibility trust unavailable")
                return
            # Supported activation might be declined by the OS. Never post a
            # key or perform a press until exact frontmost ownership is proved.
            helper(probe, "activate", child.pid, exe)
            try:
                wait_for(window, lambda v: v.get("frontmost") == child.pid, 5, "exact frontmost app")
            except ProbeError as e:
                report.set("ax_tree", "BLOCKED", str(e))
                report.set("ax_press", "BLOCKED", "no exact keyboard focus")
                report.set("native_keys", "BLOCKED", "no exact keyboard focus")
                return
            def ax():
                return helper(probe, "ax", child.pid, exe)
            try:
                actual = wait_for(ax, valid_workspace, 20, "actual Workspaces AXToolbar subtree and native menu bar")
            except ProbeError:
                actual = ax()
                if not actual.get("windowVended") or not actual.get("stillFrontmost") or actual.get("truncated") or actual.get("incomplete") or actual.get("ambiguousAncestry"):
                    report.set("ax_tree", "BLOCKED", actual)
                    report.set("ax_press", "BLOCKED", "AX tree unavailable/incomplete")
                    report.set("native_keys", "BLOCKED", "AX focus/tree incomplete")
                    return
                raise ProbeError(f"trusted complete AX tree is missing unambiguous Workspaces toolbar/menu controls: {actual}")
            report.set("ax_tree", "PASS", actual)
            stage = "ax_press"
            # This is a real platform AXPress, separate from native keyboard.
            pressed = helper(probe, "press", child.pid, exe, "Review")
            if pressed.get("blocked"):
                report.set("ax_press", "BLOCKED", pressed)
                report.set("native_keys", "BLOCKED", "native focus unavailable")
                return
            require(pressed.get("sent") is True, f"AXPress Review refused/uncertain: {pressed}")
            wait_for(lambda: app_view(client), lambda v: v["view"] == "cull", 10, "Review via AXPress")
            report.set("ax_press", "PASS", {"action": "AXPress Review", "view": "cull"})
            stage = "native_keys"
            if not pre.get("postEvent"):
                report.set("native_keys", "BLOCKED", "CGEvent posting permission unavailable")
                return
            # No retries of actual native actions. Read-only polls after each
            # post distinguish delivery from a successful function return.
            for chord, expected in (("cmd2", ("photoGrid", "squareGrid")), ("cmd1", ("cull",)), ("cmd2", ("photoGrid", "squareGrid"))):
                result = helper(probe, "key", child.pid, exe, chord)
                if result.get("blocked"):
                    report.set("native_keys", "BLOCKED", result)
                    return
                require(result.get("sent") is True, f"OS key post failed: {result}")
                wait_for(lambda: app_view(client), lambda v: v["view"] in expected, 10, f"{chord} OS route")
                require(window().get("frontmost") == child.pid, "focus changed following native key")
            report.set("native_keys", "PASS", {"sequence": ["Cmd+2 Library", "Cmd+1 Review", "Cmd+2 Library"],
                                               "method": "CGEvent.postToPid to exact verified process, not global HID/physical keyboard, ui.key or ui.menu.invoke"})
    except (ProbeError, OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired, tarfile.TarError) as exc:
        report.set(stage, "FAIL", str(exc)[:2000])
    finally:
        if child is not None:
            if child.poll() is None:
                if client is not None and not client.broken:
                    try:
                        client.request("app.quit", timeout=4)
                    except (ProbeError, OSError, ValueError, subprocess.TimeoutExpired):
                        pass  # Uncertain quit/ownership means no retry, never reconnect.
                try:
                    child.wait(timeout=7)
                except subprocess.TimeoutExpired:
                    pass
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait(timeout=3)
                report.set("quit", "FAIL" if client is not None else "BLOCKED", "terminated only the owned disposable process; graceful control quit unavailable/failed")
            else:
                report.set("quit", "PASS" if child.returncode == 0 else "FAIL", {"exit": child.returncode})
        if client is not None:
            client.close()
        for name in ("app.stdout.log", "app.stderr.log"):
            path = report.out / name
            if path.is_file() and path.stat().st_size > 256_000:
                with path.open("rb") as f:
                    f.seek(-256_000, os.SEEK_END)
                    tail = f.read()
                path.write_bytes(b"[earlier log truncated after probe validation]\n" + tail)
        report.save()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--embedded-nima", action="store_true")
    parser.add_argument("--source", required=True)
    parser.add_argument("--out", type=Path, required=True, help="new proof directory inside RUNNER_TEMP")
    args = parser.parse_args()
    try:
        root = runner_root(dict(os.environ), sys.platform, platform.machine(), embedded_nima=args.embedded_nima)
        require(args.source == os.environ.get("GITHUB_SHA"), "declared source differs from trusted main event")
        workspace = Path(os.environ["GITHUB_WORKSPACE"]).resolve(strict=True)
        require(within(args.archive, workspace) and not args.archive.is_symlink(), "archive outside runner checkout")
        args.archive = args.archive.resolve(strict=True)
        require(within(args.out, root) and args.out.resolve() != root and args.out.parent.is_dir(),
                "proof output must be within runner temp")
        args.out = args.out.resolve()
        args.out.mkdir(mode=0o700, exist_ok=False)
    except (ProbeError, KeyError, OSError) as e:
        print(f"macOS native GUI probe refused: {e}", file=sys.stderr)
        return 2
    report = Report(args.out, args.source)
    with tempfile.TemporaryDirectory(prefix="teststrip-native-window-", dir=root) as tmp:
        run_probe(args, report, Path(tmp))
    result = outcome(report.value["checks"])
    print(json.dumps({"result": result, "checks": report.value["checks"]}, default=str, sort_keys=True))
    return 1 if result == "FAIL" else 0


if __name__ == "__main__":
    sys.exit(main())
