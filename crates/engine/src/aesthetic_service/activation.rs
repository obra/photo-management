//! One explicit, cancellable activation slot. Never starts on mere request/paint.
//! Test loaders are private; production loader is exclusively the accepted pack.
use super::{Activity, Arc, AtomicBool, ModelIdentity, Ordering, Runner, mpsc};

pub(super) type AcceptedModel = (ModelIdentity, Runner);
pub(super) type Loader = Box<dyn FnOnce(&AtomicBool) -> Result<AcceptedModel, String> + Send>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AestheticStatus {
    #[default]
    Off,
    Unavailable,
    Loading,
    Ready,
    Failed,
}

struct Job {
    loader: Loader,
    cancel: Arc<AtomicBool>,
}
struct Flight {
    rx: mpsc::Receiver<Result<AcceptedModel, String>>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Activation {
    status: AestheticStatus,
    pending: Option<Job>,
    flight: Option<Flight>,
}

impl Drop for Activation {
    fn drop(&mut self) {
        self.disable();
    }
}

impl Activation {
    pub(super) fn status(&self) -> AestheticStatus {
        self.status
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.flight.is_some()
    }

    pub(super) fn disable(&mut self) {
        self.pending = None;
        if let Some(flight) = &self.flight {
            flight.cancel.store(true, Ordering::Release);
        }
        self.status = AestheticStatus::Off;
    }

    pub(super) fn request(&mut self, loader: Option<Loader>) {
        self.disable();
        if let Some(loader) = loader {
            self.status = AestheticStatus::Loading;
            self.pending = Some(Job { loader, cancel: Arc::new(AtomicBool::new(false)) });
        } else {
            self.status = AestheticStatus::Unavailable;
        }
    }

    fn collect(&mut self) -> Option<AcceptedModel> {
        let flight = self.flight.as_ref()?;
        let result = match flight.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("activation worker stopped".into()),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        let cancelled = flight.cancel.load(Ordering::Acquire);
        self.flight = None;
        if cancelled {
            return None;
        }
        match result {
            Ok(model) => {
                self.status = AestheticStatus::Ready;
                Some(model)
            }
            Err(_) => {
                self.status = AestheticStatus::Failed;
                None
            }
        }
    }

    fn dispatch(&mut self, activity: &Activity) {
        if self.flight.is_some() {
            return;
        }
        let Some(Job { loader, cancel }) = self.pending.take() else { return };
        let token = cancel.clone();
        let wake = activity.clone();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("aesthetic-activation".into()).spawn(move || {
            let result = crate::guard::catch("local aesthetic activation", || loader(&token)).and_then(|result| result);
            let _ = tx.send(result);
            wake.wake();
        });
        if thread.is_ok() {
            self.flight = Some(Flight { rx, cancel });
        } else {
            self.status = AestheticStatus::Failed;
        }
    }

    pub(super) fn pump(&mut self, activity: &Activity) -> Option<AcceptedModel> {
        let model = self.collect();
        self.dispatch(activity);
        model
    }
}

/// The production route accepts only immutable data embedded in an explicitly
/// qualified build, and only after a separate licence acknowledgement.
pub(super) fn qualified_loader(acknowledged: bool) -> Option<Loader> {
    if !acknowledged || !super::embedded_aesthetic_available() {
        return None;
    }
    #[cfg(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    ))]
    {
        use lightcraft_faces::aesthetic::{MODEL_ID, PREPROCESS_REV};
        Some(Box::new(move |cancel| {
            crate::memory::in_background(|| {
                let _permit = crate::memory::work_gate().acquire_unless(192 << 20, cancel).ok_or("activation retired")?;
                let identity = ModelIdentity::new(MODEL_ID, PREPROCESS_REV).ok_or("invalid model identity")?;
                let (model, _) = lightcraft_faces::aesthetic::load_embedded_model(|| cancel.load(Ordering::Acquire))?;
                let runner: Runner = Arc::new(move |input| model.score_prepared(input).map_err(|e| e.to_string()));
                Ok((identity, runner))
            })
        }))
    }
    #[cfg(not(all(
        feature = "embedded-aesthetics-v1",
        any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))
    )))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_faces::aesthetic::read_logits;
    use std::time::{Duration, Instant};

    fn ready() -> Result<AcceptedModel, String> {
        let identity = ModelIdentity::new("test-v1", 1).ok_or("fixture identity")?;
        let runner: Runner = Arc::new(|_| read_logits([0.0; 10]).map_err(|e| e.to_string()));
        Ok((identity, runner))
    }

    fn until(mut tick: impl FnMut() -> bool) -> Result<(), String> {
        let start = Instant::now();
        while !tick() {
            if start.elapsed() > Duration::from_secs(10) {
                return Err("activation did not complete".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    #[test]
    fn explicit_activation_off_and_unqualified_have_no_worker() {
        let mut activation = Activation::default();
        let activity = Activity::default();
        assert_eq!(activation.status(), AestheticStatus::Off);
        assert!(activation.pump(&activity).is_none());
        activation.request(None);
        assert_eq!(activation.status(), AestheticStatus::Unavailable);
        assert!(!activation.busy());
        assert!(activation.pump(&activity).is_none());
        activation.disable();
        assert_eq!(activation.status(), AestheticStatus::Off);
    }

    #[test]
    fn disable_and_reenable_drain_old_load_before_activating_new() -> Result<(), String> {
        let mut activation = Activation::default();
        let activity = Activity::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        activation.request(Some(Box::new(move |cancel| {
            started_tx.send(()).map_err(|e| e.to_string())?;
            // Deliberately noninterruptible test loader.
            release_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
            assert!(cancel.load(Ordering::Acquire));
            ready()
        })));
        assert_eq!(activation.status(), AestheticStatus::Loading);
        assert!(activation.pump(&activity).is_none());
        started_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        activation.disable();
        assert_eq!(activation.status(), AestheticStatus::Off);
        let (fresh_tx, fresh_rx) = mpsc::channel();
        activation.request(Some(Box::new(move |_| {
            fresh_tx.send(()).map_err(|e| e.to_string())?;
            ready()
        })));
        assert!(activation.pump(&activity).is_none());
        assert!(fresh_rx.try_recv().is_err(), "retired worker must drain first");
        release_tx.send(()).map_err(|e| e.to_string())?;
        let mut accepted = None;
        until(|| {
            if let Some(model) = activation.pump(&activity) {
                accepted = Some(model);
                true
            } else {
                false
            }
        })?;
        fresh_rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        assert!(accepted.is_some());
        assert_eq!(activation.status(), AestheticStatus::Ready);
        assert!(!activation.busy());
        assert!(activation.pump(&activity).is_none());
        Ok(())
    }

    #[test]
    fn failed_load_does_not_automatically_retry() -> Result<(), String> {
        let mut activation = Activation::default();
        let activity = Activity::default();
        activation.request(Some(Box::new(|_| Err("not accepted".into()))));
        until(|| {
            assert!(activation.pump(&activity).is_none());
            activation.status() == AestheticStatus::Failed
        })?;
        for _ in 0..4 {
            assert!(activation.pump(&activity).is_none());
            assert!(!activation.busy());
        }
        Ok(())
    }
}
