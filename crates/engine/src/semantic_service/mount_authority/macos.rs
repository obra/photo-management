//! Apple Silicon is deliberately closed. f_fsid, volume UUID and path
//! snapshots alone do not establish a non-reused mount incarnation.
//! EVFILT_FS and retained event-only vnode descriptors are candidates, not
//! verified authority. Forced detach/reconnect, event delivery ordering and
//! missed event failure must pass on a disposable Apple Silicon fixture.

struct Closed;

fn arm() -> Option<Closed> {
    None
}

#[test]
fn unqualified_apple_silicon_observer_refuses() {
    assert!(arm().is_none());
}
