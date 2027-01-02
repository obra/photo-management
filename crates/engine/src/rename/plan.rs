use super::fs::{MoveFs, RealFs, folded_path};
use super::moves::{
    BatchMoveError, StemShare, StemShares, has_stem_packet, move_all_guarded, move_all_shared, other_file_of_stem, rest_after_move_back,
    set_file_ops_to, share_key,
};
use super::sidecar::{PacketVersion, retry_sidecars, retry_sidecars_for_paths};
use super::tokens::{expand, split_ext};
use super::{CatalogError, EngineError, HashMap, HashSet, Op, Path, PathBuf, Photo, PhotoId, RenamePlan, Result, Session, SidecarNaming, Source};

/// The photos among `ids` a rename handles, in order: photos sharing one file (virtual copies)
/// rename once. No file-system calls.
pub fn rename_photos(cat: &lightcraft_catalog::Catalog, ids: &[PhotoId]) -> Vec<std::sync::Arc<Photo>> {
    let mut seen_paths: HashSet<String> = HashSet::new();
    ids.iter()
        .filter_map(|id| cat.photo(*id))
        .filter(|p| match &p.source {
            Source::File { path } => seen_paths.insert(path.clone()),
            _ => true,
        })
        .cloned()
        .collect()
}

/// One rename number per exposure, preserving the lead's stem for every companion.
/// Virtual copies share their master's physical file.
pub fn rename_groups(cat: &lightcraft_catalog::Catalog, ids: &[PhotoId]) -> Vec<Vec<std::sync::Arc<Photo>>> {
    if !cat.settings().pairs {
        return rename_photos(cat, ids).into_iter().map(|p| vec![p]).collect();
    }
    let mut seen = HashSet::new();
    let mut groups = Vec::new();
    for id in ids {
        let Some(p) = cat.photo(*id) else { continue };
        let lead = cat.shown_for(p.copy_of.unwrap_or(*id));
        if !seen.insert(lead) {
            continue;
        }
        let ids: Vec<_> = std::iter::once(lead).chain(cat.companions(lead).iter().copied()).collect();
        let group = rename_photos(cat, &ids);
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}

/// Worker-safe grouped rename preview, with one sequence number and collision suffix per exposure.
pub fn plan_rename_groups(groups: &[Vec<std::sync::Arc<Photo>>], template: &str, start: usize, exists: &dyn Fn(&str) -> bool) -> Vec<RenamePlan> {
    plan_rename_groups_core(groups, template, start, &|p| exists(&p.to_string_lossy()), &|a, b| RealFs.same_file(a, b))
}

fn plan_rename_groups_core(
    groups: &[Vec<std::sync::Arc<Photo>>],
    template: &str,
    start: usize,
    exists: &dyn Fn(&Path) -> bool,
    same_file: &dyn Fn(&Path, &Path) -> bool,
) -> Vec<RenamePlan> {
    // Common case retains the original planner and its claimed-prefix optimisation.
    if groups.iter().all(|g| g.len() == 1) {
        let photos: Vec<_> = groups.iter().filter_map(|g| g.first().cloned()).collect();
        return plan_rename_core(&photos, template, start, exists, same_file);
    }
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let Some(lead) = group.first() else { continue };
        let want = expand(template, lead, start.saturating_add(i));
        let (stem, _) = split_ext(&want);
        for suffix in 0.. {
            let stem = if suffix == 0 { stem.to_string() } else { format!("{stem}-{suffix}") };
            let mut plans = Vec::new();
            let mut keys = HashSet::new();
            let mut clash = false;
            for p in group {
                let (_, ext) = split_ext(&p.file_name);
                let to = if ext.is_empty() { stem.clone() } else { format!("{stem}.{ext}") };
                let (from_path, to_path, key) = match &p.source {
                    Source::File { path } => {
                        let target = Path::new(path).parent().unwrap_or_else(|| Path::new("")).join(&to);
                        let key = folded_path(&target.to_string_lossy());
                        let from = Path::new(path);
                        let same = from == target || (key == folded_path(path) && exists(&target) && same_file(from, &target));
                        if !same && exists(&target) {
                            clash = true;
                        }
                        (Some(path.clone()), Some(target.to_string_lossy().into_owned()), key)
                    }
                    Source::Demo { .. } => (None, None, format!("demo:{}", to.to_lowercase())),
                };
                // A pair can contain multiple same-extension files on a case-sensitive volume.
                // No suffix can resolve a folded self-collision. Keep the complete proposed
                // group so the common apply path can reject it without moving a file.
                if !keys.insert(key.clone()) {
                    out.extend(plans);
                    out.push(RenamePlan { id: p.id.0, from: p.file_name.clone(), to, from_path, to_path });
                    return out;
                }
                clash |= taken.contains(&key);
                plans.push(RenamePlan { id: p.id.0, from: p.file_name.clone(), to, from_path, to_path });
            }
            if !clash {
                taken.extend(keys);
                out.extend(plans);
                break;
            }
        }
    }
    out
}

/// [`Session::plan_rename`] for [`rename_photos`], with the "is this name taken on disk?" check
/// supplied: the Rename dialog plans its preview on a worker thread (a check can block on a slow
/// drive). Whether a case-only change names this very file is decided on the disk.
pub fn plan_rename_photos(photos: &[std::sync::Arc<Photo>], template: &str, start: usize, exists: &dyn Fn(&str) -> bool) -> Vec<RenamePlan> {
    plan_rename_core(photos, template, start, &|p| exists(&p.to_string_lossy()), &|a, b| RealFs.same_file(a, b))
}

/// Plan renaming `photos`: `exists` says whether something answers to a path, `same_file` whether
/// two spellings name one file (see [`MoveFs`]).
pub(super) fn plan_rename_core(
    photos: &[std::sync::Arc<Photo>],
    template: &str,
    start: usize,
    exists: &dyn Fn(&Path) -> bool,
    same_file: &dyn Fn(&Path, &Path) -> bool,
) -> Vec<RenamePlan> {
    let mut taken: HashSet<String> = HashSet::new(); // lower-case target paths/names claimed in this batch
    // Per first-choice target: how many leading suffixes are all claimed in this batch (`taken` only grows), so the
    // next photo with the same first choice starts after them instead of rebuilding each one.
    let mut claimed_prefix: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (i, p) in photos.iter().enumerate() {
        let seq = start.saturating_add(i);
        let want = expand(template, p, seq);
        let (stem, ext) = split_ext(&want);
        let (stem, ext) = (stem.to_string(), ext.to_string());
        let candidate = |k: usize| {
            if k == 0 {
                want.clone()
            } else if ext.is_empty() {
                format!("{stem}-{k}")
            } else {
                format!("{stem}-{k}.{ext}")
            }
        };
        let (to, to_path) = match &p.source {
            Source::File { path } => {
                let dir = Path::new(path).parent().map(Path::to_path_buf).unwrap_or_default();
                let base = folded_path(&dir.join(&want).to_string_lossy());
                let mut k = claimed_prefix.get(&base).copied().unwrap_or(0);
                let mut all_taken = true;
                loop {
                    let name = candidate(k);
                    let tp = dir.join(&name).to_string_lossy().to_string();
                    let key = folded_path(&tp);
                    // this very file, maybe spelled differently (case-insensitive volume)? By
                    // identity: on a case-sensitive volume `img_1.jpg` may be another photo
                    let (from, to) = (Path::new(path), Path::new(&tp));
                    let same = from == to || (key == folded_path(path) && exists(to) && same_file(from, to));
                    // free: not claimed in this batch and not on disk (unless it is this very file).
                    // A file this batch moves away still counts as taken: simple and safe.
                    let claimed = taken.contains(&key);
                    if !claimed && (same || !exists(to)) {
                        taken.insert(key);
                        if all_taken {
                            claimed_prefix.insert(base, k + 1);
                        }
                        break (name, Some(tp));
                    }
                    all_taken &= claimed;
                    k += 1;
                }
            }
            Source::Demo { .. } => {
                let base = format!("demo:{}", want.to_lowercase());
                let mut k = claimed_prefix.get(&base).copied().unwrap_or(0);
                loop {
                    let name = candidate(k);
                    if taken.insert(format!("demo:{}", name.to_lowercase())) {
                        claimed_prefix.insert(base, k + 1); // (every candidate before it was claimed: nothing but `taken` rejects a demo name)
                        break (name, None);
                    }
                    k += 1;
                }
            }
        };
        let from_path = match &p.source {
            Source::File { path } => Some(path.clone()),
            _ => None,
        };
        out.push(RenamePlan { id: p.id.0, from: p.file_name.clone(), to, from_path, to_path });
    }
    out
}

impl Session {
    /// Plan renaming `ids` with `template` (sequence numbers from `start`), resolving collisions.
    pub fn plan_rename(&self, ids: &[PhotoId], template: &str, start: usize) -> Vec<RenamePlan> {
        self.plan_rename_with(&RealFs, ids, template, start)
    }

    /// [`Session::plan_rename`] on the file system `fs`.
    pub(crate) fn plan_rename_with(&self, fs: &dyn MoveFs, ids: &[PhotoId], template: &str, start: usize) -> Vec<RenamePlan> {
        plan_rename_groups_core(&rename_groups(&self.catalog, ids), template, start, &|p| fs.exists(p), &|a, b| fs.same_file(a, b))
    }

    /// Carry out `plans`: move the files (rolled back on failure), then commit one undoable op
    /// that updates the photos (and their virtual copies).
    ///
    /// When a failure can't be fully rolled back, the files that kept their new names are
    /// committed as a smaller undoable rename, so the library points at them (nothing goes
    /// missing), and the error lists them (old → new).
    pub fn apply_rename(&mut self, plans: &[RenamePlan]) -> Result<usize> {
        self.apply_rename_with(&RealFs, plans)
    }

    /// Complete retained repairs before a file or folder change can stale their exact paths.
    pub(crate) fn repair_sidecars_with(&mut self, fs: &dyn MoveFs) -> Result<()> {
        for repair in self.pending_sidecar_repairs.iter().chain(self.undo.iter().chain(&self.redo).flat_map(|e| &e.retry_sidecars)) {
            repair.validate_repair(fs).map_err(EngineError::Other)?;
        }
        retry_sidecars(fs, &mut self.pending_sidecar_repairs).map_err(EngineError::Other)?;
        for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            retry_sidecars(fs, &mut entry.retry_sidecars).map_err(EngineError::Other)?;
        }
        Ok(())
    }

    pub(crate) fn repair_sidecars_for_paths(&mut self, paths: &[PathBuf], fs: &dyn MoveFs) -> Result<()> {
        self.validate_sidecar_packets_for_paths(paths, fs)?;
        retry_sidecars_for_paths(fs, &mut self.pending_sidecar_repairs, paths).map_err(EngineError::Other)?;
        for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            retry_sidecars_for_paths(fs, &mut entry.retry_sidecars, paths).map_err(EngineError::Other)?;
        }
        Ok(())
    }

    /// A healthy shared packet may be saved while another photo's repair is unavailable.
    /// Check its retained content too, without forcing that unrelated physical operation.
    pub(crate) fn validate_sidecar_packets_for_paths(&self, paths: &[PathBuf], fs: &dyn MoveFs) -> Result<()> {
        for repair in self.pending_sidecar_repairs.iter().chain(self.undo.iter().chain(&self.redo).flat_map(|e| &e.retry_sidecars)) {
            if paths.iter().any(|path| repair.touches(fs, path)) {
                repair.validate_repair(fs).map_err(EngineError::Other)?;
            } else {
                for packet in &repair.companions {
                    if paths.iter().any(|path| fs.same_file(path, &packet.path)) {
                        packet.validate(fs).map_err(EngineError::Other)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Only a successful application write updates a retained content version. Atomic writes
    /// replace inodes; aliases that now resolve to the written path observe the new content.
    pub(crate) fn note_sidecar_write(&mut self, path: &Path, bytes: &[u8]) {
        let version = PacketVersion::of(bytes);
        for repair in self.pending_sidecar_repairs.iter_mut().chain(self.undo.iter_mut().chain(&mut self.redo).flat_map(|e| &mut e.retry_sidecars)) {
            for packet in &mut repair.companions {
                if RealFs.same_file(path, &packet.path) {
                    packet.version = Some(version);
                }
            }
        }
    }

    /// [`Session::apply_rename`] on the file system `fs`.
    pub(crate) fn apply_rename_with(&mut self, fs: &dyn MoveFs, plans: &[RenamePlan]) -> Result<usize> {
        self.apply_file_plans(fs, plans, &|n| format!("Rename {n} Photo{}", if n == 1 { "" } else { "s" }))
    }

    /// Carry out `plans` (renames or moves to another folder): move the files with their sidecars
    /// (all or nothing), then commit one undoable op, labelled `label(count)`, that points the
    /// photos (and their virtual copies) at the new paths. Undo moves the files back.
    pub(crate) fn apply_file_plans(&mut self, fs: &dyn MoveFs, plans: &[RenamePlan], label: &dyn Fn(usize) -> String) -> Result<usize> {
        self.refuse_during_path_publication("photo.rename")?;
        // Never move a path from an obsolete preview. It may already belong to another photo.
        let mut sources = HashSet::new();
        for plan in plans {
            if let Some(from) = &plan.from_path
                && (!sources.insert(Path::new(from))
                    || plan.to_path.is_none()
                    || !matches!(self.catalog.photo(PhotoId(plan.id)).map(|p| &p.source), Some(Source::File { path }) if path == from))
            {
                return Err(EngineError::Other(format!("The rename plan for {from} is no longer valid. Plan the rename again.")));
            }
        }
        for plan in plans {
            if let (Some(from), Some(to)) = (&plan.from_path, &plan.to_path) {
                let id = PhotoId(plan.id);
                self.check_physical_source_id(id).map_err(EngineError::Other)?;
                if from != to {
                    self.check_physical_destination(id, Path::new(to)).map_err(EngineError::Other)?;
                }
            }
        }
        if self.catalog.settings().pairs {
            let by_path: HashMap<_, _> = plans.iter().filter_map(|p| p.from_path.as_deref().map(|from| (from, p))).collect();
            let target_key = |path: &str| {
                let path = Path::new(path);
                path.parent().map(|p| p.join(path.file_stem().unwrap_or_default())).map(|p| folded_path(&p.to_string_lossy()))
            };
            let mut destinations = HashSet::new();
            for plan in plans {
                if let Some(to) = plan.to_path.as_deref()
                    && !destinations.insert(folded_path(to))
                {
                    return Err(EngineError::Other("Two selected files would have the same destination; nothing moved.".into()));
                }
                let Some(photo) = self.catalog.photo(PhotoId(plan.id)) else { continue };
                let lead = self.catalog.shown_for(photo.copy_of.unwrap_or(photo.id));
                let companions = self.catalog.companions(lead);
                if companions.is_empty() {
                    continue;
                }
                for id in std::iter::once(lead).chain(companions.iter().copied()) {
                    let Some(Source::File { path }) = self.catalog.photo(id).map(|p| &p.source) else { continue };
                    let other = by_path.get(path.as_str()).and_then(|p| p.to_path.as_deref()).unwrap_or(path);
                    if plan.to_path.as_deref().and_then(target_key) != target_key(other) {
                        return Err(EngineError::Other("The file plan would split an exposure's RAW and companion; nothing moved.".into()));
                    }
                }
            }
        }
        // A partly completed rename can already have the requested photo name. Repair
        // its sidecars before treating that empty move list as a successful retry.
        self.repair_sidecars_with(fs)?;
        let mut ops = Vec::new();
        // The catalog consumes the batch. Keep only ids and borrowed targets
        // for compensation, including any copies that share a physical move.
        let mut targets = Vec::new();
        let by_path: HashMap<&str, &RenamePlan> = plans.iter().filter_map(|p| p.from_path.as_deref().map(|f| (f, p))).collect();
        for p in self.catalog.photos() {
            let plan = match &p.source {
                Source::File { path } => by_path.get(path.as_str()).copied(),
                Source::Demo { .. } => plans.iter().find(|x| x.id == p.id.0 && x.from_path.is_none()),
            };
            let Some(plan) = plan else { continue };
            let source = match &plan.to_path {
                Some(t) if matches!(&p.source, Source::File { path } if Path::new(path) == Path::new(t)) => p.source.clone(),
                Some(t) => Source::File { path: t.clone() },
                None => p.source.clone(),
            };
            if plan.to != p.file_name || source != p.source {
                if let Some(to) = plan.to_path.as_deref() {
                    targets.push((p.id, to, plan.to.clone()));
                }
                ops.push(Op::SetFile { id: p.id, file_name: plan.to.clone(), source });
            }
        }
        let n = ops.len();
        let op = Op::Batch { ops };
        let moves: Vec<(String, String)> = plans
            .iter()
            .filter_map(|pl| match (&pl.from_path, &pl.to_path) {
                (Some(a), Some(b)) if Path::new(a) != Path::new(b) => Some((a.clone(), b.clone())),
                _ => None,
            })
            .collect();
        let (shares, displaces) = self.stem_shares(fs, &moves);
        let steps = self.commits();
        if let Err(e) = move_all_guarded(fs, &moves, &shares, &displaces) {
            let message = self.follow_stuck(&op, e, true).0;
            self.keep_stem_shares(steps, shares);
            return Err(EngineError::Other(message));
        }
        if n > 0
            && let Err(err) = self.commit(&label(n), op)
        {
            let partial = matches!(err, EngineError::Catalog(CatalogError::PartlyApplied { .. }));
            let (moved_back, corrections) = self.move_back_after_rejection(fs, &moves, &shares, targets, !partial);
            // (a step left by a partly applied batch finishes its rollback on undo: the moves it makes follow these
            // decisions; a step that was not committed is not there to take them)
            if partial && let Some(rest) = self.undo.last().map(|step| step.op.clone()) {
                // (what is left of the rollback must follow the files as far as they went back, not move them again)
                let rest = rest_after_move_back(rest, &moved_back, corrections);
                if let Some(step) = self.undo.last_mut() {
                    step.op = rest;
                }
            }
            self.keep_stem_shares(steps, shares);
            if let Err(e) = moved_back {
                // sidecars left apart from their photo are repaired later: with the partial step (undo retries them) or,
                // when the catalog changed nothing, with the next rename
                if partial && let Some(step) = self.undo.last_mut() {
                    step.retry_sidecars.extend(e.pending_sidecars);
                } else {
                    self.pending_sidecar_repairs.extend(e.pending_sidecars);
                }
                let moved = if e.files_back { e.message } else { format!("the renamed files could not all be moved back: {}", e.message) };
                return Err(EngineError::Other(format!("{err}; {moved}")));
            }
            return Err(err);
        }
        self.keep_stem_shares(steps, shares);
        Ok(n)
    }

    /// Keep `shares` with the undo step committed since `steps` commits, if one was, so its undo
    /// and redo move each stem sidecar as these moves did: the library at the destination can
    /// rank the stem differently (another file there ranks first), and must not decide it again.
    fn keep_stem_shares(&mut self, steps: u64, shares: StemShares) {
        if self.commits() != steps
            && let Some(entry) = self.undo.last_mut()
        {
            super::moves::repair_inverse_names(&mut entry.op);
            entry.stem_shares = shares;
        }
    }

    /// The catalog rejected a batch after all forward moves succeeded. In a
    /// failed *reverse* batch, `stuck` means successfully restored originals.
    /// The complement is still at the forward destination, including moves
    /// never attempted. Compare both outcomes with the actual catalog paths.
    /// A new command with no partial step needs its own undo entry. Otherwise
    /// the existing recovery step takes the inverses of the logged corrections.
    pub(crate) fn move_back_after_rejection(
        &mut self,
        fs: &dyn MoveFs,
        moves: &[(String, String)],
        shares: &StemShares,
        targets: Vec<(PhotoId, impl AsRef<str>, impl AsRef<str>)>,
        undoable: bool,
    ) -> (std::result::Result<(), BatchMoveError>, Vec<Op>) {
        let back: Vec<_> = moves.iter().rev().map(|(a, b)| (b.clone(), a.clone())).collect();
        let mut result = move_all_shared(fs, &back, shares);
        let returned = result.as_ref().err().map(|e| e.stuck.iter().map(|(to, _)| to.as_str()).collect::<HashSet<_>>());
        let origins: HashMap<_, _> = moves.iter().map(|(from, to)| (to.as_str(), from.as_str())).collect();
        let mut fixes = Vec::new();
        for (id, to, planned_name) in targets {
            let to = to.as_ref();
            let Some(&from) = origins.get(to) else { continue };
            let Some(photo) = self.catalog.photo(id) else { continue };
            let Source::File { path } = &photo.source else { continue };
            let back = returned.as_ref().is_none_or(|paths| paths.contains(to));
            let actual = if back { from } else { to };
            if path == actual {
                continue;
            }
            // A file that stays at its destination keeps the display name the plan gave the photo (a
            // Move to Folder plan leaves it as it was, and it can differ from the file's name). A
            // file that went back, or a blank name (which the catalog rejects), takes the spelling
            // from the physical move.
            let planned_name = planned_name.as_ref();
            let file_name = if back || planned_name.trim().is_empty() {
                let Some(name) = Path::new(actual).file_name() else { continue };
                name.to_string_lossy().into_owned()
            } else {
                planned_name.to_owned()
            };
            let source = Source::File { path: actual.to_owned() };
            fixes.push(if back { Op::Relink { id, file_name, source, format: None, kind: None } } else { Op::SetFile { id, file_name, source } });
        }
        if fixes.is_empty() {
            return (result, Vec::new());
        }
        let label = format!("Rename {} Photo{} (partly)", fixes.len(), if fixes.len() == 1 { "" } else { "s" });
        let corrections = match self.record_file_correction(Op::Batch { ops: fixes }, undoable.then_some(&label)) {
            Ok(mut ops) => {
                // A returned file already has its catalog-only restoration
                // in the remaining rollback. Never point it back at a path
                // it has left. Only stranded files need extra physical moves.
                ops.retain(|op| matches!(op, Op::SetFile { .. }));
                ops
            }
            Err(err) => {
                let reason = format!("the library could not follow the files ({err})");
                match &mut result {
                    Err(failure) => failure.message.push_str(&format!("; {reason}")),
                    Ok(()) => result = Err(BatchMoveError { message: reason, stuck: back, pending_sidecars: Vec::new(), files_back: true }),
                }
                Vec::new()
            }
        };
        (result, corrections)
    }

    fn record_file_correction(&mut self, fix: Op, label: Option<&str>) -> Result<Vec<Op>> {
        if let Some(label) = label {
            self.commit(label, fix)?;
            return Ok(Vec::new());
        }
        let mut inverse = match self.apply_catalog(fix.clone()) {
            Ok(inverse) => inverse,
            Err(err) => {
                if matches!(err, EngineError::Catalog(CatalogError::PartlyApplied { .. })) {
                    // the correction changed the catalog in part: the journal has to say so
                    self.pending_log.push(fix);
                }
                return Err(err);
            }
        };
        super::moves::repair_inverse_names(&mut inverse);
        self.pending_log.push(fix);
        Ok(match inverse {
            Op::Batch { ops } => ops,
            op => vec![op],
        })
    }

    /// After a failed batch of moves for `op`: point the photos whose files stayed moved at
    /// their new paths (an undoable "partly" rename when `undoable`, otherwise a plain logged
    /// change), so the library matches the disk. Returns the message and, for a history retry,
    /// the correction's inverse file ops (so a retry doesn't lose the original paths).
    pub(crate) fn follow_stuck(&mut self, op: &Op, e: BatchMoveError, undoable: bool) -> (String, Vec<Op>) {
        let mut msg = e.message;
        let pending_sidecars = e.pending_sidecars;
        if e.stuck.is_empty() && (!undoable || pending_sidecars.is_empty()) {
            return (msg, Vec::new());
        }
        let to: HashSet<&str> = e.stuck.iter().map(|m| m.1.as_str()).collect();
        let mut keep = Vec::new();
        set_file_ops_to(op, &to, &mut keep);
        for op in &mut keep {
            super::moves::repair_inverse_names(op);
        }
        let list: Vec<String> = e.stuck.iter().map(|(a, b)| format!("{a} → {b}")).collect();
        let n = e.stuck.len();
        let s = if n == 1 { "" } else { "s" };
        let fix = Op::Batch { ops: keep };
        let label = if n == 0 { "Repair Rename Sidecars".to_string() } else { format!("Rename {n} Photo{s} (partly)") };
        let mut inverses = Vec::new();
        let applied = self.record_file_correction(fix, undoable.then_some(&label)).map(|ops| {
            inverses = ops;
            if undoable && let Some(entry) = self.undo.last_mut() {
                entry.retry_sidecars.extend(pending_sidecars);
            }
        });
        match applied {
            Ok(()) if n > 0 => msg
                .push_str(&format!(". {n} file{s} could not be moved back and kept the new name; the library now points there: {}", list.join(", "))),
            Ok(()) => {}
            Err(err) => msg.push_str(&format!(
                ". {n} file{s} could not be moved back and the library could not follow ({err}); relink with Find Missing Photos: {}",
                list.join(", ")
            )),
        }
        (msg, inverses)
    }

    /// How each file `moves` takes from the library stands to the stem sidecar of its stem
    /// ([`StemShare`]), worked out while the library still has the files at their old paths.
    pub(crate) fn stem_shares(&self, fs: &dyn MoveFs, moves: &[(String, String)]) -> (StemShares, HashMap<String, String>) {
        if moves.is_empty() {
            return (StemShares::new(), HashMap::new());
        }
        let from: HashSet<&str> = moves.iter().map(|(a, _)| a.as_str()).collect();
        let moving: Vec<&std::sync::Arc<Photo>> = self
            .catalog
            .photos()
            .filter(|p| p.copy_of.is_none() && matches!(&p.source, Source::File { path } if from.contains(path.as_str())))
            .collect();
        let ids: Vec<PhotoId> = moving.iter().map(|p| p.id).collect();
        let owners = crate::sidecar::StemOwners::among(&self.catalog, &ids);
        let mut by_path: HashMap<&str, StemShare> = HashMap::new();
        let mut kinds: HashMap<&str, lightcraft_catalog::MediaKind> = HashMap::new();
        for p in moving {
            let Source::File { path } = &p.source else { continue };
            kinds.entry(path.as_str()).or_insert(p.kind);
            let share = match owners.owns_shared(p) {
                None => StemShare::Alone,
                Some(true) => StemShare::Owner,
                Some(false) => StemShare::Sibling,
            };
            // Two records of one file (virtual copies) rank as two files of the stem: the file
            // owns the stem sidecar when either of them does.
            let entry = by_path.entry(path.as_str()).or_insert(share);
            if share == StemShare::Owner {
                *entry = StemShare::Owner;
            }
        }
        // In a library that names stem sidecars after the stem, a file that owns one or has no catalogued file of
        // its stem, and moves to a name whose stem another catalogued file will own (one that ranks first there: a
        // raw, or a file whose name sorts first), takes its packet under its own file's name instead: the stem
        // sidecar there is that file's (the library as it is now stands for the library after the move, but for
        // the files that move).
        let arriving: Vec<(&str, lightcraft_catalog::MediaKind)> =
            moves.iter().filter_map(|(a, b)| kinds.get(a.as_str()).map(|k| (b.as_str(), *k))).collect();
        let at_destination = (self.xmp.naming == SidecarNaming::Stem)
            .then(|| crate::sidecar::ImportStems::for_moves(Some(&self.catalog), arriving.iter().copied(), &from));
        let mut shares = StemShares::new();
        for (a, b) in moves {
            let Some(mut share) = by_path.get(a.as_str()).copied() else { continue };
            if matches!(share, StemShare::Owner | StemShare::Alone)
                && !crate::sidecar::same_stem(a, b)
                && at_destination.as_ref().is_some_and(|stems| !stems.owns(b))
            {
                // (with no stem packet to carry along there is nothing to demote, and nothing for undo to promote)
                share = match (has_stem_packet(fs, a), share) {
                    (false, _) => StemShare::Sibling,
                    (true, StemShare::Owner) => StemShare::Demoted,
                    (true, _) => StemShare::DemotedAlone,
                };
            }
            // The lone file owns the stem sidecar of a shared destination. Remember that for undo and repairs
            // even when it has no packet yet: one it saves there later is its own, and undo takes it back
            // instead of leaving it to block redo. Not when a file on disk shares the stem at home.
            if share == StemShare::Alone
                && at_destination.as_ref().is_some_and(|stems| stems.displaces.contains_key(b))
                && !crate::sidecar::same_stem(a, b)
                && !other_file_of_stem(fs, a)
            {
                share = StemShare::Owner;
            }
            shares.insert(share_key(a, b), share);
        }
        (shares, at_destination.map(|s| s.displaces).unwrap_or_default())
    }

    /// Preflight physical history moves before repairing any packets or moving any original.
    /// Only a pure file-rename history (no folder or Trash step) can use ordered vacates.
    /// Mixed history retains the strict destination check against the live catalog.
    pub(crate) fn check_history_file_custody(&self, op: &Op, allow_ordered_vacates: bool) -> std::result::Result<(), String> {
        if allow_ordered_vacates && only_set_file_history(op) {
            return self.check_ordered_history_file_custody(op);
        }
        for (id, to, _) in file_sources(op) {
            let Some(photo) = self.catalog.photo(id) else { continue };
            if let Source::File { path: from } = &photo.source
                && Path::new(from) != Path::new(&to)
            {
                self.check_physical_source_id(id)?;
                self.check_physical_destination(id, Path::new(&to))?;
            }
        }
        Ok(())
    }

    fn check_ordered_history_file_custody(&self, op: &Op) -> std::result::Result<(), String> {
        let sources = file_sources(op);
        let mut groups: HashMap<&str, (&str, Vec<PhotoId>)> = HashMap::new();
        for (id, to, _) in &sources {
            let Some(photo) = self.catalog.photo(*id) else { continue };
            let Source::File { path: from } = &photo.source else { continue };
            if Path::new(from) == Path::new(to) {
                continue;
            }
            // Even an earlier departing group cannot own an ambiguous source.
            self.check_physical_source_id(*id)?;
            let group = groups.entry(from.as_str()).or_insert((to.as_str(), Vec::new()));
            if Path::new(group.0) != Path::new(to) {
                return Err("One physical source has competing history destinations; nothing moved.".into());
            }
            group.1.push(*id);
        }

        let empty = HashSet::new();
        let mut vacating: HashMap<String, HashSet<PhotoId>> = HashMap::new();
        let mut destinations = crate::originals::PlannedDestinations::default();
        // This is the actual collapsed physical-move order. A later group may
        // take an exact old pathname only after the earlier group has vacated
        // it, and only for the records explicitly moving with that group.
        // Exact spelling here is deliberately stricter than Path equality.
        for (from, to) in self.file_moves(op) {
            let (_, ids) = groups.remove(from.as_str()).ok_or("missing physical history move owner")?;
            if !destinations.claim(Path::new(&to)) {
                return Err("Independent history moves would claim the same pathname; nothing moved.".into());
            }
            let earlier = vacating.get(&to).unwrap_or(&empty);
            for id in &ids {
                self.check_relocation_destination(*id, Path::new(&to), &empty, earlier, false)?;
            }
            vacating.insert(from, ids.into_iter().collect());
        }
        Ok(())
    }

    /// Physical moves to the final `SetFile` destination of each photo. A merged history
    /// batch can rename the same photo repeatedly; intermediate catalog paths need no file.
    pub(crate) fn file_moves(&self, op: &Op) -> Vec<(String, String)> {
        let mut pending = vec![op];
        let mut order = Vec::new();
        let mut targets = HashMap::new();
        while let Some(op) = pending.pop() {
            match op {
                Op::Batch { ops } => pending.extend(ops.iter().rev()),
                Op::SetFile { id, source, .. } if targets.insert(*id, source).is_none() => {
                    order.push(*id);
                }
                _ => {}
            }
        }
        // Virtual copies share one physical move, keeping the original batch order.
        let mut seen = HashSet::new();
        order
            .into_iter()
            .filter_map(|id| {
                let Source::File { path: to } = targets.get(&id).copied()? else { return None };
                let Source::File { path: from } = &self.catalog.photo(id)?.source else { return None };
                (Path::new(from) != Path::new(to) && seen.insert(from)).then(|| (from.clone(), to.clone()))
            })
            .collect()
    }
}

/// A mixed catalog history may have other pathname claims. Do not grant
/// an ordered physical-move exception for it.
fn only_set_file_history(op: &Op) -> bool {
    let mut pending = vec![op];
    while let Some(step) = pending.pop() {
        match step {
            Op::Batch { ops } => pending.extend(ops),
            Op::SetFile { .. } => {}
            _ => return false,
        }
    }
    true
}

/// The file path each photo ends at after `op` (nested batches included: the last `SetFile` of a
/// photo), in the order photos first appear: what [`Session::file_moves`] moves them to, with the
/// display name that `SetFile` gives.
pub(crate) fn file_sources(op: &Op) -> Vec<(PhotoId, String, String)> {
    let mut pending = vec![op];
    let mut order = Vec::new();
    let mut last: HashMap<PhotoId, (&Source, &str)> = HashMap::new();
    while let Some(op) = pending.pop() {
        match op {
            Op::Batch { ops } => pending.extend(ops.iter().rev()),
            // (the insert runs for every `SetFile`: the last one stays)
            Op::SetFile { id, source, file_name } if last.insert(*id, (source, file_name.as_str())).is_none() => order.push(*id),
            _ => {}
        }
    }
    order
        .into_iter()
        .filter_map(|id| match last.get(&id) {
            Some((Source::File { path }, name)) => Some((id, path.clone(), (*name).to_owned())),
            _ => None,
        })
        .collect()
}
