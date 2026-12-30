//! Foreground, selected historical preview search. No survey dispatch,
//! persistent index, original path, automatic marks, or external model API.
use super::{
    MAX_PILOT_EXPOSURES, MAX_QUERY_BYTES, ModelSpace, Refusal, RetainedPreviewWitness, Scope, Session,
    provider::ApprovedInstalledSource,
    retained_preview_search::{PreviewInput, prepare_retained},
};
use lightcraft_catalog::PhotoId;
use lightcraft_semantic::{DIM, QualificationTower, Tower};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// An opaque, non-serializable current action, never equal after cancel/restart.
#[derive(Clone)]
pub struct SelectedPreviewTicket(Arc<()>);

impl SelectedPreviewTicket {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectedPreviewHit {
    pub member: PhotoId,
    /// Relative model ranking only, not probability or identity.
    pub score: f64,
    thumbnail: Thumbnail,
}
impl SelectedPreviewHit {
    pub fn thumbnail_size(&self)->[usize;2]{self.thumbnail.size}
    pub fn thumbnail_rgb(&self)->&[u8]{&self.thumbnail.rgb}
}
#[derive(Clone,PartialEq)]
struct Thumbnail{size:[usize;2],rgb:Arc<[u8]>}
impl std::fmt::Debug for Thumbnail{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("Thumbnail").field("size",&self.size).finish_non_exhaustive()}}
fn thumbnail([w,h]:[usize;2],rgb:&[u8])->Result<Thumbnail,Refusal>{
 if w==0||h==0||w.checked_mul(h).and_then(|n|n.checked_mul(3))!=Some(rgb.len()){return Err(Refusal::NoWitness)}
 let edge=w.max(h);let sw=if edge<=160{w}else{(w*160/edge).max(1)};let sh=if edge<=160{h}else{(h*160/edge).max(1)};
 if [sw,sh]==[w,h]{return Ok(Thumbnail{size:[w,h],rgb:Arc::from(rgb)})}
 let mut out=Vec::with_capacity(sw*sh*3);
 for y in 0..sh{let y0=y*h/sh;let y1=(y+1)*h/sh;for x in 0..sw{let x0=x*w/sw;let x1=(x+1)*w/sw;let mut sum=[0u64;3];for yy in y0..y1{for xx in x0..x1{let p=(yy*w+xx)*3;for c in 0..3{sum[c]+=u64::from(rgb[p+c]);}}}let count=((y1-y0)*(x1-x0)) as u64;out.extend(sum.map(|v|((v+count/2)/count)as u8));}}
 Ok(Thumbnail{size:[sw,sh],rgb:out.into()})
}


#[derive(Clone, Debug, PartialEq)]
pub enum SelectedPreviewStatus {
    Running,
    Stopped,
    Failed(String),
    Ready { eligible: usize, covered: usize, hits: Vec<SelectedPreviewHit> },
}

#[derive(Default)]
pub(crate) struct Owner {
    current: Option<Current>,
    flight: Option<Flight>,
}
struct Current {
    ticket: SelectedPreviewTicket,
    scope: Scope,
    rows: BTreeMap<PhotoId, RetainedPreviewWitness>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    status: SelectedPreviewStatus,
}
struct Flight {
    ticket: SelectedPreviewTicket,
    handle: JoinHandle<Result<Vec<SelectedPreviewHit>, Refusal>>,
    // The worker holds a second Arc, so dropping the whole Session cannot
    // release the process slot while an abandoned child is still in a model.
    _slot: Arc<Slot>,
}
static BUSY: AtomicBool = AtomicBool::new(false);
pub(super) struct Slot;
impl Slot {
    pub(super) fn acquire() -> Option<Arc<Self>> {
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Arc::new(Self))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

impl Owner {
    pub(super) fn withdraw(&mut self) {
        if let Some(c) = self.current.take() {
            c.cancel.store(true, Ordering::Release);
        }
        self.reap();
    }

    fn reap(&mut self) {
        if !self.flight.as_ref().is_some_and(|f| f.handle.is_finished()) {
            return;
        }
        if let Some(f) = self.flight.take() {
            let result = f.handle.join().unwrap_or(Err(Refusal::BadVector));
            if let Some(c) = self.current.as_mut().filter(|c| c.ticket.same(&f.ticket) && !c.cancel.load(Ordering::Acquire)) {
                c.status = match result {
                    Ok(hits) if hits.len() == c.rows.len() => SelectedPreviewStatus::Ready { eligible: c.rows.len(), covered: hits.len(), hits },
                    Ok(_) => SelectedPreviewStatus::Failed("Not all selected previews could be searched.".into()),
                    Err(Refusal::Stale) => SelectedPreviewStatus::Stopped,
                    Err(_) => SelectedPreviewStatus::Failed("Selected previews could not be searched.".into()),
                };
            }
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.withdraw();
        // Dropping a running JoinHandle detaches; its Arc<Slot> remains held
        // in the actual worker until exit, never granting overlapping model.
    }
}

trait Math {
    fn image(&mut self, id: PhotoId, input: &PreviewInput) -> Result<[f32; DIM], Refusal>;
    fn text(&mut self, query: &str) -> Result<[f32; DIM], Refusal>;
}

struct LocalMath {
    source: ApprovedInstalledSource,
    image: Option<QualificationTower>,
}
impl Math for LocalMath {
    fn image(&mut self, _: PhotoId, input: &PreviewInput) -> Result<[f32; DIM], Refusal> {
        if self.image.is_none() {
            self.image = Some(self.source.load_tower(Tower::Image).map_err(|_| Refusal::BadVector)?);
        }
        let tower = self.image.as_ref().ok_or(Refusal::Inactive)?;
        Ok(*tower.image_embedding(&input.image).map_err(|_| Refusal::BadVector)?.values())
    }
    fn text(&mut self, query: &str) -> Result<[f32; DIM], Refusal> {
        drop(self.image.take());
        let tokens = self.source.prepare_query(query).map_err(|_| Refusal::BadQuery)?;
        let tower = self.source.load_tower(Tower::Text).map_err(|_| Refusal::BadVector)?;
        Ok(*tower.text_embedding(&tokens).map_err(|_| Refusal::BadVector)?.values())
    }
}

fn checkpoint(cancel: &AtomicBool, deadline: Instant) -> Result<(), Refusal> {
    if cancel.load(Ordering::Acquire) || Instant::now() >= deadline { Err(Refusal::Stale) } else { Ok(()) }
}
fn rank(
    rows: BTreeMap<PhotoId, RetainedPreviewWitness>,
    query: String,
    cancel: &AtomicBool,
    deadline: Instant,
    mut math: impl Math,
) -> Result<Vec<SelectedPreviewHit>, Refusal> {
    let space = ModelSpace::new(DIM).ok_or(Refusal::BadVector)?;
    let mut values = Vec::with_capacity(rows.len());
    for (id, witness) in rows {
        checkpoint(cancel, deadline)?;
        let input = prepare_retained(&witness)?;
        checkpoint(cancel, deadline)?;
        let feature = math.image(id, &input)?;
        checkpoint(cancel, deadline)?;
        values.push((id, space.normalize(&feature)?, thumbnail(input.size,&input.rgb)?));
    }
    let text = space.normalize(&math.text(&query)?)?;
    checkpoint(cancel, deadline)?;
    let mut hits =
        values.into_iter().map(|(member, image, thumbnail)| Ok(SelectedPreviewHit { member, score: image.dot(&text)?, thumbnail })).collect::<Result<Vec<_>, Refusal>>()?;
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.member.cmp(&b.member)));
    checkpoint(cancel, deadline)?;
    Ok(hits)
}

impl Session {
    /// No source read or scheduling. Report the number of selected exposure
    /// leads with actual retained ordinary-worker preview pairs available.
    pub fn selected_preview_coverage(&self) -> Result<(usize, usize), String> {
        let scope = Scope::capture_explicit(self).map_err(|_| "Select one to eight visible exposures.".to_string())?;
        Ok((scope.members.len(), scope.members.iter().filter(|&&id| self.semantic_retained_preview_witness(id).is_some()).count()))
    }

    /// Explicit foreground action. Provisioning cannot be forged by CLI/UI.
    /// No work starts until the sealed provider actually owns a prepared model.
    pub fn start_selected_preview_search(&mut self, query: &str, consent: bool) -> Result<SelectedPreviewTicket, String> {
        if !consent {
            return Err("Search was not requested.".into());
        }
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err("Enter a short description.".into());
        }
        let (eligible, covered) = self.selected_preview_coverage()?;
        if eligible != covered {
            return Err("Some selected exposures have no retained preview.".into());
        }
        let source = self.semantic_provision.issue().map_err(|e| match e {
            super::provider::Refusal::Memory => "Not enough memory for local search.".to_string(),
            _ => "Local model not prepared.".to_string(),
        })?;
        self.start_preview_with(query, move || LocalMath { source, image: None })
    }

    fn start_preview_with<M: Math>(&mut self, query: &str, math: impl FnOnce() -> M + Send + 'static) -> Result<SelectedPreviewTicket, String> {
        self.preview_owner.reap();
        if self.preview_owner.flight.is_some() || self.preview_owner.current.is_some() {
            return Err("Previous preview search is still active.".into());
        }
        if query.trim().is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err("Enter a short description.".into());
        }
        if !self.semantic_survey_idle() {
            return Err("Wait for preview work to finish.".into());
        }
        let scope = Scope::capture_explicit(self).map_err(|_| "Select one to eight visible exposures.".to_string())?;
        if scope.members.is_empty() || scope.members.len() > MAX_PILOT_EXPOSURES {
            return Err("Select one to eight visible exposures.".into());
        }
        let mut rows = BTreeMap::new();
        let mut worker_rows = BTreeMap::new();
        for &id in &scope.members {
            let read = || self.semantic_retained_preview_witness(id).ok_or_else(|| "Selected preview is not retained.".to_string());
            let owner = read()?;
            let worker = read()?;
            if !owner.same(&worker) {
                return Err("Selected previews changed.".into());
            }
            rows.insert(id, owner);
            worker_rows.insert(id, worker);
        }
        let ticket = SelectedPreviewTicket(Arc::new(()));
        let cancel = Arc::new(AtomicBool::new(false));
        let deadline = Instant::now() + Duration::from_secs(15);
        let slot = Slot::acquire().ok_or_else(|| "Previous preview search is still finishing.".to_string())?;
        let worker_slot = slot.clone();
        let stopped = cancel.clone();
        let query = query.to_owned();
        let handle = std::thread::Builder::new()
            .name("selected-preview-search".into())
            .spawn(move || {
                let _held = worker_slot;
                rank(worker_rows, query, &stopped, deadline, math())
            })
            .map_err(|_| "Could not start preview search.".to_string())?;
        self.preview_owner.flight = Some(Flight { ticket: ticket.clone(), handle, _slot: slot });
        self.preview_owner.current = Some(Current { ticket: ticket.clone(), scope, rows, cancel, deadline, status: SelectedPreviewStatus::Running });
        Ok(ticket)
    }

    /// Public UI read: an old opaque ticket cannot observe or cancel a new
    /// action. Current scope/cache revalidated before each displayed result.
    pub fn selected_preview_status(&mut self, ticket: &SelectedPreviewTicket) -> SelectedPreviewStatus {
        self.preview_owner.reap();
        let valid = self.preview_owner.current.as_ref().is_some_and(|c| {
            c.ticket.same(ticket)
                && !c.cancel.load(Ordering::Acquire)
                && (!matches!(c.status, SelectedPreviewStatus::Running) || Instant::now() < c.deadline)
                && self.semantic_survey_idle()
                && Scope::capture_explicit(self).is_ok_and(|now| now.same(&c.scope))
                && c.rows.iter().all(|(&id, w)| self.semantic_retained_preview_witness(id).is_some_and(|now| w.same(&now)))
        });
        if !valid {
            self.cancel_selected_preview_search(ticket);
            return SelectedPreviewStatus::Stopped;
        }
        self.preview_owner.current.as_ref().map_or(SelectedPreviewStatus::Stopped, |c| c.status.clone())
    }

    /// Exact current represented exposure only; no source, mark or edit command.
    pub fn select_selected_preview_hit(&mut self,ticket:&SelectedPreviewTicket,member:PhotoId)->Result<(),String>{
        if self.interaction_serial().is_some(){return Err("Finish the current edit before selecting a preview.".into())}
        match self.selected_preview_status(ticket){SelectedPreviewStatus::Ready{hits,..} if hits.iter().any(|h|h.member==member)=>{},_=>return Err("Preview result is no longer current.".into())}
        self.preview_owner.withdraw();self.selection=crate::Selection::single(member);self.active_mask=None;self.active_spot=None;Ok(())
    }

    /// The exact action is retired immediately; its worker stays reserved
    /// until joined. A late cancellation cannot affect a replacement.
    pub fn cancel_selected_preview_search(&mut self, ticket: &SelectedPreviewTicket) {
        if self.preview_owner.current.as_ref().is_some_and(|c| c.ticket.same(ticket)) {
            self.preview_owner.withdraw();
        }
    }

    /// Foreground command/lens/library/modal-close boundary. No result survives.
    pub fn retire_selected_preview_search(&mut self) {
        self.preview_owner.withdraw();
    }
}

#[cfg(test)]
#[path = "preview_worker_tests.rs"]
pub(crate) mod tests;
