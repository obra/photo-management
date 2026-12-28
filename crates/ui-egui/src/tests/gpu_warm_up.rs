//! A test is a process of its own under nextest, and that process ends as soon as the test
//! returns. Photos in the library or an explicit GPU request start the GPU device warm-up on a thread of its own; a process
//! that ends while that thread is still loading the driver crashes there (issue #620; in CI,
//! tests killed by SIGSEGV after they had passed). So dropping the app waits for a warm-up that
//! is still in flight. This exercises that wait with a substitute warm-up held on the same gate,
//! so it needs no GPU, no device and no race.

use std::sync::mpsc;
use std::time::Duration;

use crate::{LightcraftApp, Services};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropping_the_app_waits_for_a_warm_up_that_is_in_flight() {
    // In flight from here until `hold` is dropped (test support in the gpu crate, on the gate the
    // real warm-up enters)
    let hold = lightcraft_engine::gpu::hold_warm_up_for_test().expect("the warm-up gate is open in a test");
    assert!(!lightcraft_engine::gpu::wait_warm_up(Duration::ZERO), "the substitute warm-up is in flight");
    let (tx, rx) = mpsc::channel::<&'static str>();
    let dropping = std::thread::spawn(move || {
        // Built here, not moved in: `LightcraftApp` is not `Send` (its host-service callbacks are
        // not), and this test does not need it to be. An app that never ran a frame has nothing of
        // its own pending, so the only thing that can hold up its drop is the warm-up wait.
        let app = LightcraftApp::new(lightcraft_engine::Session::new(), Services { png: None, ..Default::default() });
        tx.send("dropping").unwrap();
        drop(app);
        tx.send("dropped").unwrap();
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(30)).unwrap(), "dropping");
    // The drop has not returned while the warm-up is held. The one second is only the
    // observation window for that — the thread is already past "dropping", sent after the
    // construction and just before the drop, so an unwaiting drop would have torn the app down
    // and returned well inside it — and the proof is the step after: releasing the hold is what
    // lets the drop return.
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(1)),
        Err(mpsc::RecvTimeoutError::Timeout),
        "dropping the app returned while a warm-up was in flight"
    );
    drop(hold);
    assert_eq!(rx.recv_timeout(Duration::from_secs(30)).unwrap(), "dropped");
    dropping.join().unwrap();
}

/// A fresh process keeps GPU globals private to this test. Hold a real warm-up gate and announce
/// an unfinished window device so no GPU driver is needed and completion cannot race.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_query_without_wait_returns_while_warm_up_is_held() {
    const CHILD: &str = "TESTSTRIP_TEST_GPU_QUERY_HOLD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::gpu_warm_up::gpu_query_without_wait_returns_while_warm_up_is_held", "--nocapture"])
            .env(CHILD, "1")
            .env("LIGHTCRAFT_GPU", "1")
            .env_remove("LIGHTCRAFT_GPU_BACKEND")
            .env_remove("WGPU_BACKEND")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return;
    }
    use lightcraft_engine::gpu;
    use serde_json::{Value, json};
    gpu::set_window_device_pending(true);
    gpu::set_enabled(false);
    let hold = gpu::hold_warm_up_for_test().expect("a real warm-up gate in flight");
    assert!(!gpu::ready());
    assert!(!gpu::wait_warm_up(Duration::ZERO));
    let (started_tx, started_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let query = std::thread::spawn(move || {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::new(), Default::default());
        app.ui.settings.gpu = false;
        let mut h = crate::headless::Headless::new(app, [480.0, 320.0], 1.0);
        started_tx.send(()).unwrap();
        let reply = h.request("engine.execute", json!({"command":"app.gpu","params":{"enabled":true,"wait":false}}), Duration::from_secs(10));
        reply_tx.send(reply).unwrap();
        let _ = release_rx.recv();
    });
    started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let reply = reply_rx.recv_timeout(Duration::from_secs(10)).expect("wait:false must answer before the held warm-up finishes");
    assert_eq!(reply["ok"], true, "{reply}");
    let result = &reply["result"];
    assert_eq!(result["enabled"], true, "{result}");
    for field in ["available", "adapter", "reason"] {
        assert_eq!(result.get(field), Some(&Value::Null), "{field}: {result}");
    }
    assert!(!gpu::ready(), "the device must still be pending");
    assert!(!gpu::wait_warm_up(Duration::ZERO), "the real warm-up gate must still be held");
    drop(hold);
    assert!(gpu::wait_warm_up(Duration::ZERO));
    release_tx.send(()).unwrap();
    query.join().unwrap();
    gpu::set_enabled(false);
    gpu::set_window_device_pending(false);
}
