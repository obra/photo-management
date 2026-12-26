#![cfg(unix)]
//! MCP startup with empty and partially readable photo folders.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[test]
fn empty_folder_still_serves() {
    let dir = folder("mcp-empty-folder");
    let out = initialize(&[&dir]);
    assert_serves(&out);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn truncated_folder_scan_with_no_photos_prevents_startup() {
    let dir = folder("mcp-truncated-folder");
    let deep = (0..lightcraft_engine::walk::MAX_DEPTH).fold(dir.clone(), |path, _| path.join("d"));
    std::fs::create_dir_all(&deep).unwrap();
    let out = initialize(&[&dir]);
    assert_rejected(&out, &dir, "folder scan reached its limit");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn unreadable_root_prevents_startup_even_with_a_readable_photo() {
    use std::os::unix::fs::PermissionsExt;

    let dir = folder("mcp-unreadable-folder");
    let blocked = dir.join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    let permissions = blocked.metadata().unwrap().permissions();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&blocked).is_ok() {
        std::fs::set_permissions(&blocked, permissions).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        lightcraft_testkit::skip!(System, "the test user can list a folder with no permissions");
        return;
    }

    let photo = dir.join("reachable.png");
    let image = lightcraft_raster::Rgba8::from_fn(32, 32, |_, _| [100, 120, 140, 255]);
    lightcraft_mcp::write_image(&photo, &image, 92).unwrap();
    let alone = initialize(&[&blocked]);
    let partial = initialize(&[&dir]);
    let rejected = initialize(&[&photo, &blocked]);
    // Restore permissions before assertions so a failing test does not strand an
    // inaccessible directory, but retain the actual fixture until all outputs are checked.
    std::fs::set_permissions(&blocked, permissions).unwrap();
    // Confinement deliberately refuses the whole input set instead of partially traversing it.
    assert_rejected(&alone, &blocked, "Permission denied");
    assert_rejected(&partial, &dir, "Permission denied");
    assert_rejected(&rejected, &blocked, "Permission denied");
    std::fs::remove_dir_all(dir).unwrap();
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lightcraft-cli-test-{}", std::process::id())).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn initialize(paths: &[&Path]) -> Output {
    let root = paths[0].parent().unwrap().to_str().unwrap();
    let mut child = Command::new(super::binary())
        .args(["mcp", "--automation-read-root", root, "--automation-write-root", root])
        .args(paths)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n").unwrap();
    drop(input);
    child.wait_with_output().unwrap()
}

fn assert_serves(out: &Output) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected MCP startup to succeed: {stderr}");
    assert!(stderr.contains("serving MCP on stdio"), "CLI must reach the MCP transport: {stderr}");
    assert!(stdout.contains("\"id\":1") && stdout.contains("\"result\""), "initialize must be answered: {stdout}");
}

fn assert_rejected(out: &Output, folder: &Path, reason: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected MCP startup to fail: {stderr}");
    assert!(!stderr.contains("serving MCP on stdio"), "{stderr}");
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["id"], 1, "{reply}");
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(message.contains(reason) && message.contains(folder.to_str().unwrap()), "{message}");
}
