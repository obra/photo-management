//! A bounded latest-request-wins worker for large, ordinary view queries.
//! No partial list, and no result from an obsolete request, is ever published.

use lightcraft_catalog::{Catalog, Filter, Listing, Sort};
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestKey {
    pub revision: u64,
    pub stops: Option<u64>,
    pub view: String,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Request {
    pub key: RequestKey,
    pub catalog: Catalog,
    pub filter: Filter,
    pub sort: Sort,
    pub stacked: bool,
    pub now: String,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Job {
    request: Request,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    next: Option<Job>,
    running: Option<Arc<AtomicBool>>,
    ready: Option<(RequestKey, Option<Listing>)>,
    closed: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

pub(crate) struct Worker {
    shared: Shared,
}

impl Worker {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start() -> std::io::Result<Self> {
        let shared: Shared = Default::default();
        let on_thread = shared.clone();
        std::thread::Builder::new().name("lc-view-query".into()).spawn(move || Self::run(&on_thread))?;
        Ok(Self { shared })
    }

    #[cfg(target_arch = "wasm32")]
    pub fn start() -> std::io::Result<Self> {
        Err(std::io::Error::other("view worker unavailable in browser"))
    }

    pub fn request(&self, request: Request) {
        let (state, wake) = &*self.shared;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        Self::cancel_locked(&mut state);
        state.next = Some(Job { request, cancel: Arc::new(AtomicBool::new(false)) });
        wake.notify_one();
    }

    pub fn ready(&self) -> Option<(RequestKey, Option<Listing>)> {
        self.shared.0.lock().unwrap_or_else(PoisonError::into_inner).ready.take()
    }

    pub fn cancel(&self) {
        let mut state = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        Self::cancel_locked(&mut state);
    }

    fn cancel_locked(state: &mut State) {
        if let Some(cancel) = &state.running {
            cancel.store(true, Ordering::Release);
        }
        state.next = None;
        state.ready = None;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run(shared: &Shared) {
        let (state, wake) = &**shared;
        loop {
            let mut locked = state.lock().unwrap_or_else(PoisonError::into_inner);
            while !locked.closed && locked.next.is_none() {
                locked = wake.wait(locked).unwrap_or_else(PoisonError::into_inner);
            }
            if locked.closed {
                return;
            }
            let Some(Job { request, cancel }) = locked.next.take() else { continue };
            locked.running = Some(cancel.clone());
            drop(locked);
            let Request { key, catalog, filter, sort, stacked, now } = request;
            lightcraft_catalog::rules::set_now(Some(now));
            let list =
                crate::guard::catch("view query worker", || Listing::of_while(&catalog, filter, sort, stacked, &|| cancel.load(Ordering::Acquire)))
                    .unwrap_or_else(|e| {
                        log::warn!("view query worker: {e}");
                        None
                    });
            // Drop the COW snapshot before publishing to minimise the first edit's cost.
            drop(catalog);
            let mut locked = state.lock().unwrap_or_else(PoisonError::into_inner);
            locked.running = None;
            if !locked.closed && !cancel.load(Ordering::Acquire) {
                locked.ready = Some((key, list));
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let (state, wake) = &*self.shared;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        Self::cancel_locked(&mut state);
        state.closed = true;
        wake.notify_one();
    }
}
