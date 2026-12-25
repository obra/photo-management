//! One history step takes back the part of an import it added: whatever number of commits brought its photos in, each says which import it
//! came with. The step holds nothing but what a removal would not bring back: which photos had been in Local before.

use lightcraft_catalog::{Op, Photo, PhotoId};

use super::ledger::Status;
use crate::{Result, Session, UndoEntry};

/// The step's name in the Edit menu.
const LABEL: &str = "Add Photos";

/// Make import `id` one step of the history, unless it is one already (it was paused or interrupted, and goes on).
pub(super) fn begin(s: &mut Session, id: u32) -> Result<()> {
    if s.undo.iter().any(|e| e.ingest.is_some_and(|(import, _)| import == id)) {
        return Ok(());
    }
    let first = s.catalog.next_photo_id();
    s.commit(LABEL, Op::Batch { ops: Vec::new() })?;
    if let Some(step) = s.undo.last_mut() {
        step.ingest = Some((id, first));
        step.leave_sidecars = true;
    }
    Ok(())
}

/// Import `id` took these photos from Local into the library: undoing it puts them back.
pub(super) fn note_promoted(s: &mut Session, id: u32, photos: impl Iterator<Item = PhotoId>) {
    if let Some(UndoEntry { op: Op::Batch { ops }, .. }) = s.undo.iter_mut().rev().find(|e| e.ingest.is_some_and(|(import, _)| import == id)) {
        ops.extend(photos.map(|id| Op::SetLocal { id, local: true }));
    }
}

/// Before `step` is undone: work out what its import added, as things stand now. An import still under way ends.
pub(crate) fn prepare(s: &mut Session, step: &mut UndoEntry) {
    let Some((id, first)) = step.ingest else { return };
    super::stop(s, id);
    let added: Vec<PhotoId> = s.catalog.photos().filter(|p| came_with(p, id) && p.id >= first).map(|p| p.id).collect();
    let mut ops = vec![s.catalog.delete_photos_permanently_ops(&added)];
    ops.extend(from_local(std::mem::replace(&mut step.op, Op::Batch { ops: Vec::new() })));
    step.op = Op::Batch { ops };
}

fn came_with(p: &Photo, import: u32) -> bool {
    p.ingest == Some(import)
}

/// The part of a step's op that says which photos came from Local.
fn from_local(op: Op) -> Vec<Op> {
    match op {
        Op::Batch { ops } => ops.into_iter().flat_map(from_local).collect(),
        op @ Op::SetLocal { .. } => vec![op],
        _ => Vec::new(),
    }
}

pub(crate) fn undone(s: &mut Session, import: Option<(u32, PhotoId)>) {
    if let Some((id, first)) = import {
        let partial = s.catalog.photos().any(|p| came_with(p, id) && p.id < first);
        if partial {
            super::invalidate_from(s, id, first.0);
        } else {
            super::set_status(s, id, |_| Status::Undone);
        }
    }
}

/// `import` was done again; `undo` would take it back photo by photo: the step needs only what [`prepare`] can't find out.
pub(crate) fn redone(s: &mut Session, import: Option<(u32, PhotoId)>, undo: Op) -> Op {
    let Some((id, first)) = import else { return undo };
    let partial = s.catalog.photos().any(|p| came_with(p, id) && p.id < first);
    super::set_status(s, id, |before| if !partial && before == Status::Finished { Status::Finished } else { Status::Interrupted });
    Op::Batch { ops: from_local(undo) }
}
