//! Commands shared by the desktop, CLI and MCP for one cull run.
use lightcraft_catalog::{ColorLabel, Op, PhotoId, cull_receipt::Decision};
use lightcraft_cull::board::Board;
use lightcraft_cull::run::{Mark, Moved, Place, Run, Scope};
use lightcraft_preview::Hash128;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd};
use crate::{Result, Session, cull_run};

fn has_run(s: &Session) -> std::result::Result<(), String> {
    if s.cull_run.is_some() { Ok(()) } else { Err("no cull run is open".into()) }
}

/// UI callers echo both values returned by state. A reused photo id in
/// another library/run is not the photo the user was looking at.
/// A completed run can be retained for its receipt after changing the grouping
/// preference, but its old stage/board commands must not mutate the new grouping.
fn old_pair_mode(s: &Session) -> bool {
    s.cull_run.as_ref().is_some_and(|run| !run.pair_scope_matches(&s.catalog))
}

fn context(s: &Session, p: &Value, command: &str) -> Result<()> {
    if old_pair_mode(s) {
        return Err(bad(command, "exposure grouping changed or is unknown; start a new Cull run"));
    }
    if let Some(run) = p.get("run")
        && run.as_u64() != s.cull_run.as_ref().map(|cull| cull.serial)
    {
        return Err(bad(command, "the cull run changed"));
    }
    if let Some(generation) = p.get("libraryGeneration")
        && generation.as_u64() != Some(s.library_generation())
    {
        return Err(bad(command, "the library changed"));
    }
    Ok(())
}

fn quality_required(s: &Session, p: &Value, command: &str) -> Result<bool> {
    let required = match p.get("requireDecisionQuality") {
        None => s.cull_run.as_ref().is_some_and(|r| r.run().observed_only()),
        Some(v) => v.as_bool().ok_or_else(|| bad(command, "requireDecisionQuality must be true or false"))?,
    };
    if required
        && (p.get("run").and_then(Value::as_u64) != s.cull_run.as_ref().map(|r| r.serial)
            || p.get("libraryGeneration").and_then(Value::as_u64) != Some(s.library_generation()))
    {
        return Err(bad(command, "decision-quality actions require the current run and libraryGeneration"));
    }
    Ok(required)
}
fn require_picture(s: &Session, p: &Value, id: u64, command: &str) -> Result<bool> {
    let required = quality_required(s, p, command)?;
    // Comparison and Board may only use ordinary survey presentation.
    // A Stage-only display can qualify the currently owned individual/Keep
    // gesture, never a different view's decision.
    let seen = if command == "cull.keep" || command.starts_with("cull.board") {
        s.cull_seen_stamp(PhotoId(id)).is_some()
    } else {
        s.cull_seen_decision(PhotoId(id))
    };
    if required && !seen {
        return Err(bad(command, "the frame has not been presented at decision quality"));
    }
    Ok(required)
}
fn presented(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.presented";
    let run = p.get("run").and_then(Value::as_u64).ok_or_else(|| bad(C, "run is required"))?;
    let generation = p.get("libraryGeneration").and_then(Value::as_u64).ok_or_else(|| bad(C, "libraryGeneration is required"))?;
    let id = p.get("photo").and_then(Value::as_u64).map(PhotoId).ok_or_else(|| bad(C, "photo is required"))?;
    let stamp = p.get("stamp").and_then(Value::as_str).and_then(Hash128::parse).ok_or_else(|| bad(C, "the displayed image's stamp is required"))?;
    s.cull_presented(run, generation, id, stamp)?;
    Ok(json!({"photo":id.0,"decisionSeen":true}))
}
fn survey(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.survey";
    context(s, p, C)?;
    let visible = match p.get("visible") {
        None => Vec::new(),
        Some(v) => {
            let ids = v.as_array().ok_or_else(|| bad(C, "visible must be an array of photo ids"))?;
            if ids.len() > 128 {
                return Err(bad(C, "at most 128 visible ids"));
            }
            ids.iter().map(|v| v.as_u64().map(PhotoId).ok_or_else(|| bad(C, "invalid visible photo id"))).collect::<Result<Vec<_>>>()?
        }
    };
    let pause = p.get("pause").map(|v| v.as_bool().ok_or_else(|| bad(C, "pause must be true or false"))).transpose()?.unwrap_or(false);
    let ahead = p.get("stopsAhead").map(|v| v.as_u64().filter(|n| *n <= 4).ok_or_else(|| bad(C, "stopsAhead must be 0..4"))).transpose()?.unwrap_or(3)
        as usize;
    let (active, verdict) = s.cull_survey_tick(&visible, pause, ahead);
    let mut result = state_after_stack_check(s, p, true)?;
    result["surveyActive"] = json!(active);
    result["comparing"] = json!(s.survey_comparing());
    result["verdict"] = json!(verdict);
    Ok(result)
}
fn state(s: &mut Session, p: &Value) -> Result<Value> {
    state_after_stack_check(s, p, false)
}

fn state_after_stack_check(s: &mut Session, p: &Value, stack_check_done: bool) -> Result<Value> {
    if old_pair_mode(s) {
        return Ok(json!({"active":false,"reason":"Exposure grouping changed or is unknown; start a new Cull run"}));
    }
    s.sync_cull();
    // Survey already checked (or deliberately deferred) the source partition.
    // Do not defeat the large-run throttle merely by serializing its result.
    if !stack_check_done {
        s.sync_cull_stack_updates(false);
    }
    // A state query must not advertise a recommendation made before an edit/reload.
    if p.get("pause").and_then(Value::as_bool) != Some(true) && s.cull_run.as_ref().is_some_and(|r| r.run.best(r.run.place().stop).is_some()) {
        s.cull_refresh_recommendations(2);
    }
    let Some(cull) = &s.cull_run else { return Ok(json!({"active":false})) };
    let run = cull.run();
    let pos = run.place();
    let frames: Vec<Value> = run
        .stops()
        .frames(pos.stop as usize)
        .iter()
        .filter(|key| run.shows(**key))
        .map(|key| json!({"id":key,"flag":run.mark(*key),"seen":run.is_seen(*key),"decisionSeen":s.cull_seen_decision(PhotoId(*key)),"skipped":run.is_skipped(*key)}))
        .collect();
    let verdict = s.cull_cached_verdict();
    let plan = cull.plan(&s.catalog).map(|plan| {
        let mut value=json!({"kept":plan.keep,"alsoKept":plan.also_kept,"exposures":plan.exposures,"rejected":plan.reject,"wasRejected":plan.was_rejected,"leftOut":plan.left_out});
        if plan.exposure_variation {
            value["exposureVariation"]=json!(true);
            if plan.exposure_protection_uncertain{value["exposureProtectionUncertain"]=json!(true);}
        }
        if let Some(clock)=plan.clock_protection{value["clockProtection"]=json!(clock);}
        if let Some(ticket)=&plan.protection_ticket{value["protectionTicket"]=json!(ticket);}
        value
    });
    let mut value = json!({"active":true,"run":cull.serial,"libraryGeneration":s.library_generation(),"name":cull.name,"photo":cull.staged(),"decisionSeen":cull.staged().is_some_and(|id|s.cull_seen_decision(PhotoId(id))),"place":pos,"position":run.position(),
      "counts":run.counts(),"scope":run.scope(),"shown":run.shown(),"hidden":run.counts().photos.saturating_sub(run.shown()),
      "autoAdvance":run.auto_advance(),"landOnBest":run.land_on_best(),"plain":cull.plain,"observedOnly":run.observed_only(),
      "frames":frames,"why":run.stops().why(pos.stop as usize),"plan":plan,
      "saveProblem":cull.save_problem(),"stackUpdatesReady":cull.stack_updates_ready(),"verdict":verdict,"comparing":s.survey_comparing(),"recommended":if cull.plain || verdict.is_none() || cull.implicit_protection(&s.catalog,pos.stop as usize){None}else{run.best(pos.stop)} });
    if cull.staged().is_some_and(|key| cull.requires_original_choice(&s.catalog, key)) {
        value["requiresOriginalChoice"] = json!(true);
    }
    Ok(value)
}

fn start(s: &mut Session, p: &Value) -> Result<Value> {
    let source_only =
        p.get("sourceOnly").map(|v| v.as_bool().ok_or_else(|| bad("cull.start", "sourceOnly must be true or false"))).transpose()?.unwrap_or(false);
    let named = [p.get("ids"), p.get("id")].into_iter().any(|v| v.is_some_and(|v| !v.is_null()));
    if source_only && named {
        return Err(bad("cull.start", "sourceOnly cannot be combined with ids or id"));
    }
    let explicit = named || (!source_only && s.selection.ids.len() > 1);
    let ids = if explicit { s.gesture_targets(p)? } else { s.cull_source_ids() };
    let name = p.get("name").and_then(Value::as_str).unwrap_or("Cull run").to_owned();
    let mut source = if explicit {
        let mut keys: Vec<_> = ids.iter().map(|id| s.catalog.shown_for(*id).0).collect();
        keys.sort_unstable();
        keys.dedup();
        json!({"selection":keys})
    } else {
        json!({"source":s.source,"folder":s.library_folder,"filter":s.filter,"browse":s.browse,"narrow":s.narrow})
    };
    if s.catalog.settings().pairs {
        source["pairMode"] = json!(true);
    }
    let source = source.to_string();
    let restart = p.get("restart").and_then(Value::as_bool).unwrap_or(false);
    let observed = p.get("observedOnly").map(|v| v.as_bool().ok_or_else(|| bad("cull.start", "observedOnly must be true or false"))).transpose()?;
    s.start_cull_observed(&ids, name, source, restart, observed)?;
    state(s, p)
}

fn moved(s: &mut Session, movement: Option<Moved>) -> Result<Value> {
    let mut result = state(s, &Value::Null)?;
    result["moved"] = json!(match movement {
        Some(Moved::To(_)) => "to",
        Some(Moved::Finished) => "finished",
        _ => "edge",
    });
    Ok(result)
}
fn navigation(s: &mut Session, p: &Value, f: impl FnOnce(&mut Run) -> Moved) -> Result<Value> {
    context(s, p, "cull navigation")?;
    s.cull_refresh_recommendations(3);
    let movement = s.cull_moved(f);
    moved(s, movement)
}

fn staged(s: &mut Session, p: &Value, cmd: &str) -> Result<u64> {
    context(s, p, cmd)?;
    s.sync_cull();
    let key = s.cull_run.as_ref().and_then(|r| r.staged()).ok_or_else(|| bad(cmd, "no shown frame is staged"))?;
    if let Some(photo) = p.get("photo")
        && photo.as_u64() != Some(key)
    {
        return Err(bad(cmd, "the frame on stage has changed"));
    }
    Ok(key)
}
fn require_original_choice_resolved(s: &Session, key: u64, cmd: &str) -> Result<()> {
    if s.cull_run.as_ref().is_some_and(|run| run.requires_original_choice(&s.catalog, key)) {
        return Err(bad(cmd, "Different original decisions. Open Exposure files or turn linked actions off to mark a file separately."));
    }
    Ok(())
}
fn require_exact_plan(p: &Value, plan: &lightcraft_cull::run::Commit, cmd: &str) -> Result<()> {
    if p.get("expectedPlan").is_some() && (plan.exposure_variation || plan.clock_protection.is_some()) && plan.protection_ticket.is_none() {
        return Err(bad(cmd, "protected comparison needs a current opening ticket"));
    }
    if let Some(expected) = p.get("expectedPlan")
        && serde_json::to_value(plan).ok().as_ref() != Some(expected)
    {
        return Err(bad(cmd, "the exact comparison group plan changed; review the displayed frames again"));
    }
    Ok(())
}

fn commit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.commit";
    let chosen = staged(s, p, C)?;
    require_original_choice_resolved(s, chosen, C)?;
    let observed = require_picture(s, p, chosen, C)?;
    s.end_interaction()?;
    require_picture(s, p, chosen, C)?;
    s.cull_refresh_recommendations(3);
    require_original_choice_resolved(s, chosen, C)?;
    let plan = s.cull_run.as_ref().and_then(|r| r.plan(&s.catalog)).ok_or_else(|| bad(C, "nothing to commit"))?;
    // An explicit comparison receipt is rechecked after ending interaction
    // and pumping the recommendation state, immediately before any flags.
    if s.cull_run.as_ref().is_some_and(|c| c.clock_scope_ticket_required(&s.catalog, plan.stop as usize))
        && (observed || plan.clock_protection.is_none())
        && (p.get("expectedPlan").is_none() || plan.protection_ticket.is_none())
    {
        return Err(bad(C, "clock-protected Keep needs a current displayed plan"));
    }
    require_exact_plan(p, &plan, C)?;
    let cursor = s.cull_cursor();
    let lesson = s.cull_lesson(&plan, observed);
    let frames = s.cull_run.as_ref().map_or(0, |r| r.run.stops().frames(plan.stop as usize).len());
    let changed = s.cull_stage_marks(plan.marks(), "Commit stack", plan.keep, Decision::Keep, &plan.left_out, lesson.is_some())?;
    let movement = s.cull_run.as_mut().map(|r| r.run.committed_plan(&plan));
    if changed {
        s.cull_paced(plan.stop, movement == Some(Moved::Finished), frames);
    }
    s.remember_cull_cursor(cursor, changed);
    s.cull_learn(lesson, changed);
    let mut r = moved(s, movement)?;
    r["kept"] = json!(plan.keep);
    r["alsoKept"] = json!(plan.also_kept);
    r["exposures"] = json!(plan.exposures);
    r["wasRejected"] = json!(plan.was_rejected);
    r["rejected"] = json!(plan.reject);
    r["leftOut"] = json!(plan.left_out);
    if plan.exposure_variation {
        r["exposureVariation"] = json!(true);
        if plan.exposure_protection_uncertain {
            r["exposureProtectionUncertain"] = json!(true);
        }
    }
    if let Some(clock) = plan.clock_protection {
        r["clockProtection"] = json!(clock);
    }
    Ok(r)
}
fn keep(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.keep";
    context(s, p, C)?;
    // The comparison names the chosen frame explicitly. A stale or hidden
    // frame must not turn the comparison into a decision about a different photo.
    let active = staged(s, &Value::Null, C)?;
    let keys = [p.get("left"), p.get("right")];
    let key = match keys {
        [Some(left), None] => left.as_u64(),
        [None, Some(right)] => right.as_u64(),
        _ => None,
    }
    .ok_or_else(|| bad(C, "name the chosen left or right photo id"))?;
    let valid = s.cull_run.as_ref().is_some_and(|cull| {
        let run = cull.run();
        run.shows(key) && run.stops().stop_of(key) == run.stops().stop_of(active)
    });
    if !valid {
        return Err(bad(C, "chosen frame is not in the shown stack"));
    }
    require_original_choice_resolved(s, key, C)?;
    let observed = require_picture(s, p, key, C)?;
    let clock_scope_required =
        s.cull_run.as_ref().is_some_and(|c| c.run.stops().stop_of(key).is_some_and(|stop| c.clock_scope_ticket_required(&s.catalog, stop)));
    if clock_scope_required || p.get("expectedPlan").is_some() {
        let plan =
            s.cull_run.as_ref().and_then(|r| r.plan_for(&s.catalog, key)).ok_or_else(|| bad(C, "the exact comparison group plan is unavailable"))?;
        if clock_scope_required
            && (observed || plan.clock_protection.is_none())
            && (p.get("expectedPlan").is_none() || plan.protection_ticket.is_none())
        {
            return Err(bad(C, "clock-protected comparison needs a current displayed plan"));
        }
        require_exact_plan(p, &plan, C)?;
    }
    if let Some(cull) = &mut s.cull_run {
        cull.run.go_to(key);
    }
    let mut params = p.clone();
    params["photo"] = json!(key);
    commit(s, &params)
}
fn skip(s: &mut Session, p: &Value) -> Result<Value> {
    staged(s, p, "cull.skip")?;
    s.cull_refresh_recommendations(3);
    let Some(cull) = &mut s.cull_run else { return Err(bad("cull.skip", "no run")) };
    let before = cull.run.place().stop;
    let frames = cull.run.stops().frames(before as usize).len();
    let movement = cull.run.skip();
    s.cull_paced(before, movement == Moved::Finished, frames);
    moved(s, Some(movement))
}
fn decide(s: &mut Session, p: &Value, mark: Mark, label: &str) -> Result<Value> {
    let key = staged(s, p, "cull decision")?;
    require_original_choice_resolved(s, key, "cull decision")?;
    require_picture(s, p, key, "cull decision")?;
    s.end_interaction()?;
    require_picture(s, p, key, "cull decision")?;
    s.cull_refresh_recommendations(3);
    let cursor = s.cull_cursor();
    let decision = match mark {
        Mark::Pick => Decision::Pick,
        Mark::Reject => Decision::Reject,
        Mark::None => Decision::Clear,
    };
    let changed = s.cull_stage_marks([(key, mark)], label, key, decision, &[], false)?;
    // An unlinked explicit decision changes only the physical RAW. A picked
    // companion keeps the exposure picked; a still-open companion prevents
    // the exposure from becoming rejected. The run never invents a mark.
    let actual = cull_run::mark(&s.catalog, key);
    let movement = s.cull_run.as_mut().map(|r| r.run.decided(key, actual, mark != Mark::None));
    s.remember_cull_cursor(cursor, changed);
    moved(s, movement)
}
fn go(s: &mut Session, p: &Value) -> Result<Value> {
    context(s, p, "cull.go")?;
    if let Some(id) = p.get("photo") {
        let id = id.as_u64().ok_or_else(|| bad("cull.go", "photo must be a whole number"))?;
        navigation(s, p, |r| if r.shows(id) { r.go_to(id) } else { Moved::Edge })
    } else {
        let stop =
            p.get("stop").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok()).ok_or_else(|| bad("cull.go", "supply a photo or stop"))?;
        let frame = p.get("frame").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok());
        navigation(s, p, |r| match frame {
            None if r.stops().frames(stop as usize).iter().any(|id| r.shows(*id)) => r.go_to_stop(stop),
            Some(frame) if r.stops().frames(stop as usize).get(frame as usize).is_some_and(|id| r.shows(*id)) => r.go(Place { stop, frame }),
            _ => Moved::Edge,
        })
    }
}
fn scope(s: &mut Session, p: &Value) -> Result<Value> {
    context(s, p, "cull.scope")?;
    let scope = p.get("scope").map(|v| serde_json::from_value::<Scope>(v.clone()).map_err(|_| bad("cull.scope", "unknown scope"))).transpose()?;
    let from_start =
        p.get("fromStart").map(|v| v.as_bool().ok_or_else(|| bad("cull.scope", "fromStart must be true or false"))).transpose()?.unwrap_or(false);
    let scope_transition = s.cull_run.as_ref().is_some_and(|cull| {
        let current = cull.run.scope();
        from_start || scope.unwrap_or_else(|| current.next()) != current
    });
    if scope_transition {
        // A failed retirement must not publish another scope or allow a
        // later return to this one to revive an old displayed ticket.
        s.retire_cull_scope()?;
    }
    // Even choosing the same scope can reset its transient shown classes
    // (NeverSeen) or restart the review. Treat each explicit scope request
    // as a new presentation without changing legacy page semantics.
    if let Some(cull) = &mut s.cull_run {
        cull.clear_window_board();
    }
    navigation(s, p, |r| {
        let scope = scope.unwrap_or_else(|| r.scope().next());
        if from_start { r.review(scope) } else { r.set_scope(scope) }
    })
}
fn option(s: &mut Session, p: &Value) -> Result<Value> {
    context(s, p, "cull.option")?;
    let parse = |key: &str| p.get(key).map(|v| v.as_bool().ok_or_else(|| bad("cull.option", format!("{key} must be true or false")))).transpose();
    let (auto, best, plain, observed) = (parse("autoAdvance")?, parse("landOnBest")?, parse("plain")?, parse("observedOnly")?);
    if let Some(r) = &mut s.cull_run {
        if let Some(v) = observed {
            r.set_observed_only(v);
        }
        if let Some(v) = auto {
            r.run.set_auto_advance(v);
        }
        if let Some(v) = best {
            r.run.set_land_on_best(v);
        }
        if let Some(v) = plain {
            r.plain = v;
            if v {
                r.run.clear_best();
            }
        }
    }
    state(s, p)
}
fn rate(s: &mut Session, p: &Value) -> Result<Value> {
    let id = staged(s, p, "cull.rate")?;
    require_original_choice_resolved(s, id, "cull.rate")?;
    require_picture(s, p, id, "cull.rate")?;
    let rating = p.get("rating").and_then(Value::as_u64).filter(|v| *v <= 5).ok_or_else(|| bad("cull.rate", "rating must be 0..5"))? as u8;
    let ops = cull_run::targets(&s.catalog, id)
        .into_iter()
        .filter_map(|id| {
            let photo = s.catalog.photo(id)?;
            (photo.in_library() && photo.rating != rating).then_some(Op::SetRating { id, rating })
        })
        .collect::<Vec<_>>();
    if !ops.is_empty() {
        s.commit("Rate photo", Op::Batch { ops })?;
    }
    state(s, p)
}
fn label(s: &mut Session, p: &Value) -> Result<Value> {
    let id = staged(s, p, "cull.label")?;
    require_original_choice_resolved(s, id, "cull.label")?;
    require_picture(s, p, id, "cull.label")?;
    let label = match p.get("label") {
        Some(Value::Null) => None,
        Some(Value::String(v)) if v.eq_ignore_ascii_case("none") => None,
        Some(Value::String(v)) => Some(ColorLabel::parse(v).ok_or_else(|| bad("cull.label", "unknown label"))?),
        _ => return Err(bad("cull.label", "supply a label or null")),
    };
    let ops = cull_run::targets(&s.catalog, id)
        .into_iter()
        .filter_map(|id| {
            let photo = s.catalog.photo(id)?;
            (photo.in_library() && photo.label != label).then_some(Op::SetLabel { id, label })
        })
        .collect::<Vec<_>>();
    if !ops.is_empty() {
        s.commit("Label photo", Op::Batch { ops })?;
    }
    state(s, p)
}
fn summary(s: &mut Session, p: &Value) -> Result<Value> {
    let mut r = state(s, p)?;
    if p.get("ids").and_then(Value::as_bool) == Some(true)
        && let Some(run) = s.cull_run.as_ref().map(|r| r.run())
    {
        let mut buckets: [Vec<u64>; 5] = Default::default();
        for &key in run.stops().all() {
            let i = match run.mark(key) {
                Some(Mark::Pick) => 0,
                Some(Mark::Reject) => 1,
                _ if !run.is_seen(key) => 2,
                _ if run.is_skipped(key) => 3,
                _ => 4,
            };
            buckets[i].push(key);
        }
        let [picked, rejected, never_seen, skipped, undecided] = buckets;
        r["ids"] = json!({"picked":picked,"rejected":rejected,"neverSeen":never_seen,"skipped":skipped,"undecided":undecided});
    }
    Ok(r)
}
fn board(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.board";
    context(s, p, C)?;
    s.sync_cull();
    let generation = s.library_generation();
    let Some(cull) = &mut s.cull_run else { return Err(bad(C, "no cull run is open")) };
    if cull.window_board() {
        return Err(bad(C, "continuous board is open; use cull.boardWindow"));
    }
    let rows = p.get("rows").map(|v| v.as_u64().filter(|v| (1..=100).contains(v)).ok_or_else(|| bad(C, "rows must be 1..100"))).transpose()?;
    let board = cull.board.get_or_insert_with(|| Board::open(&cull.run, rows.unwrap_or(10) as usize));
    if let Some(rows) = rows {
        board.set_rows_per_page(&cull.run, rows as usize);
    }
    if let Some(page) = p.get("page") {
        let page = page.as_u64().and_then(|v| usize::try_from(v).ok()).ok_or_else(|| bad(C, "invalid page"))?;
        board.turn_to(&cull.run, page);
    }
    board.refresh(&cull.run);
    board_state(cull, generation, &s.catalog)
}

/// A draft or exact row tuple may remain identical across a photo edit,
/// but the pixels that licensed a decision did not. Retire both the row
/// paint and its token before any command can reuse the old gesture.
fn retire_stale_window_stamps(s: &mut Session) {
    let stale = s.cull_run.as_ref().is_some_and(|cull| cull.stale_board_window_stamps(|id| s.cull_seen_stamp(id)));
    if stale && let Some(cull) = &mut s.cull_run {
        cull.invalidate_window_presentation();
    }
}

fn board_window(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.boardWindow";
    context(s, p, C)?;
    let first = p.get("firstRow").map(|v| v.as_u64().and_then(|v| usize::try_from(v).ok()).ok_or_else(|| bad(C, "invalid firstRow"))).transpose()?;
    let count = p
        .get("rows")
        .map(|v| v.as_u64().filter(|v| (1..=100).contains(v)).map(|v| v as usize).ok_or_else(|| bad(C, "rows must be 1..100")))
        .transpose()?;
    s.sync_cull();
    retire_stale_window_stamps(s);
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(C, "no cull run is open"))?;
    let run = &cull.run;
    if let Some(board) = cull.board.as_mut().filter(|board| board.window_matches(run)) {
        let first = first.or_else(|| board.window_start()).unwrap_or(0);
        let count = count.or_else(|| board.window_count()).unwrap_or(10);
        if !board.set_window(&cull.run, first, count) {
            return Err(bad(C, "firstRow is not in the frozen board"));
        }
    } else {
        // Validate the requested window before replacing a legacy board or
        // allocating fresh presentation authority. Opening alone sees no image.
        let count = count.unwrap_or(10);
        let mut board = Board::open_window(&cull.run, count);
        if let Some(first) = first
            && !board.set_window(&cull.run, first, count)
        {
            return Err(bad(C, "firstRow is not in the frozen board"));
        }
        cull.clear_board();
        cull.board = Some(board);
    }
    board_state(cull, generation, &s.catalog)
}

fn protect_board_recommendations(cull: &mut cull_run::CullRun, catalog: &lightcraft_catalog::Catalog) {
    let protected: Vec<_> = cull
        .board
        .as_ref()
        .into_iter()
        .flat_map(|b| b.rows())
        .filter_map(|row| (row.oversized.is_none() && cull.implicit_protection(catalog, row.stop as usize)).then_some(row.stop))
        .collect();
    for stop in protected {
        cull.run.set_best(stop, None);
    }
    if let Some(board) = &mut cull.board {
        board.refresh(&cull.run);
    }
}

fn board_state(cull: &mut cull_run::CullRun, generation: u64, catalog: &lightcraft_catalog::Catalog) -> Result<Value> {
    protect_board_recommendations(cull, catalog);
    let token = cull.refresh_board_window_token()?;
    let board = cull.board.as_ref().ok_or_else(|| bad("cull.board", "board is not open"))?;
    let rows: Vec<Value> = board
        .rows()
        .iter()
        .map(|r| {
            // An explanatory fact from this same frozen row publication.
            // It is not a new decision or camera-trigger authority.
            let why = cull.run.stops().why(r.stop as usize);
            if let Some(n) = r.oversized {
                // Hidden is deliberately unknown: not every member was scanned.
                json!({"stop":r.stop,"why":why,"oversized":n,"frames":[],"hidden":null,"proposed":null,"keep":[],"chosen":false,"onScreen":false})
            } else {
                let stop=r.stop as usize;
                let exposure=cull.exposure_variation(catalog,stop);
                let clock=cull.clock_protection(catalog,stop);
                let protected=exposure||clock.is_some();
                let mut value=json!({"stop":r.stop,"why":why,"frames":r.frames,"hidden":r.hidden,"proposed":if protected {None}else{r.proposed},"keep":r.keep,"chosen":r.chosen,"onScreen":r.on_screen});
                if exposure {
                    value["exposureVariation"]=json!(true);
                    if cull.exposure_protection_uncertain(catalog,stop){value["exposureProtectionUncertain"]=json!(true);}
                }
                if let Some(clock)=clock{value["clockProtection"]=json!(clock);}
                if cull.scope_ticket_required(catalog,stop) && let Some(ticket)=cull.decision_scope_ticket(catalog,stop) {
                    value["protectionTicket"]=json!(ticket);
                }
                value
            }
        })
        .collect();
    Ok(if let Some(token) = token {
        json!({"run":cull.serial,"libraryGeneration":generation,"firstRow":board.window_start(),"totalRows":board.stacks(),"window":token,"rows":rows})
    } else {
        let reauth = board.rows().iter().any(|row| row.oversized.is_none() && cull.legacy_scope_reauth(catalog, row.stop as usize));
        let mut value = json!({"run":cull.serial,"page":board.page(),"pages":board.pages(),"rows":rows});
        if reauth {
            value["legacyPresentationRequired"] = json!(true);
            if let Some(ticket) = cull.legacy_scope_ticket(catalog) {
                value["legacyPresentationTicket"] = json!(ticket);
            }
        }
        value
    })
}

fn require_legacy_exposure_ticket(
    cull: &cull_run::CullRun,
    catalog: &lightcraft_catalog::Catalog,
    stop: u32,
    p: &Value,
    command: &str,
) -> Result<()> {
    if cull.legacy_scope_reauth(catalog, stop as usize) {
        let ticket = cull.legacy_scope_ticket(catalog);
        if ticket.is_none() || p.get("legacyPresentationTicket").and_then(Value::as_str) != ticket.as_deref() {
            return Err(bad(command, "the re-evaluated row needs a current legacy presentation ticket; reopen the board"));
        }
    }
    Ok(())
}

/// Refresh first: a stale token can never follow a change to row material,
/// scope or partition. Even an explicitly metadata-only continuous client
/// must echo the run, library and window. Legacy page clients retain their
/// established parameter contract, but a stale continuous command cannot
/// become a legacy action just because that board was replaced.
fn board_context(s: &mut Session, p: &Value, command: &str) -> Result<bool> {
    context(s, p, command)?;
    s.sync_cull();
    retire_stale_window_stamps(s);
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(command, "no cull run is open"))?;
    protect_board_recommendations(cull, &s.catalog);
    let board = cull.board.as_mut().ok_or_else(|| bad(command, "board is not open"))?;
    board.refresh(&cull.run);
    let token = cull.refresh_board_window_token()?;
    if let Some(token) = token {
        if p.get("run").and_then(Value::as_u64) != Some(cull.serial)
            || p.get("libraryGeneration").and_then(Value::as_u64) != Some(generation)
            || p.get("window").and_then(Value::as_u64) != Some(token)
        {
            return Err(bad(command, "the continuous board presentation changed"));
        }
        if cull.run.observed_only() && p.get("requireDecisionQuality").and_then(Value::as_bool) == Some(false) {
            return Err(bad(command, "observed continuous boards require decision-quality frames"));
        }
        Ok(true)
    } else if p.get("window").is_some() {
        Err(bad(command, "the continuous board is no longer open"))
    } else {
        Ok(false)
    }
}

fn board_choose(s: &mut Session, p: &Value, only: bool) -> Result<Value> {
    let command = if only { "cull.boardKeepOnly" } else { "cull.boardToggle" };
    let continuous = board_context(s, p, command)?;
    let id = p.get("photo").and_then(Value::as_u64).ok_or_else(|| bad(command, "supply a photo of this board view"))?;
    require_picture(s, p, id, command)?;
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(command, "no cull run is open"))?;
    if !continuous {
        let row = cull
            .board
            .as_ref()
            .and_then(|board| board.rows().iter().find(|row| row.oversized.is_none() && row.frames.contains(&id)))
            .ok_or_else(|| bad(command, "the photo is not on this board view"))?;
        require_legacy_exposure_ticket(cull, &s.catalog, row.stop, p, command)?;
    }
    let board = cull.board.as_mut().ok_or_else(|| bad(command, "no review board is open"))?;
    if !board.point_at(id) {
        return Err(bad(command, "the photo is not on this board view"));
    }
    let applied = if only { board.keep_only(&cull.run).is_some() } else { board.toggle(&cull.run).is_some() };
    if continuous && !applied {
        return Err(bad(command, "board row has changed"));
    }
    board_state(cull, generation, &s.catalog)
}

fn board_seen(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.boardSeen";
    let continuous = board_context(s, p, C)?;
    let stop = p.get("stop").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok()).ok_or_else(|| bad(C, "invalid stop"))?;
    let frames: Vec<u64> =
        serde_json::from_value(p.get("frames").cloned().unwrap_or(Value::Null)).map_err(|_| bad(C, "supply the fully displayed frames"))?;
    let row_is_current = s
        .cull_run
        .as_ref()
        .and_then(|cull| cull.board.as_ref())
        .is_some_and(|board| board.rows().iter().any(|r| r.oversized.is_none() && r.stop == stop && r.frames == frames));
    if !row_is_current {
        return Err(bad(C, "board row has changed"));
    }
    if !continuous {
        let cull = s.cull_run.as_ref().ok_or_else(|| bad(C, "no cull run is open"))?;
        require_legacy_exposure_ticket(cull, &s.catalog, stop, p, C)?;
    }
    let quality = quality_required(s, p, C)?;
    if quality && frames.len() > 2048 {
        return Err(bad(C, "a row exceeds the bounded decision-quality acknowledgment capacity"));
    }
    let stamps = if quality {
        frames
            .iter()
            .map(|key| {
                let id = PhotoId(*key);
                s.cull_seen_stamp(id).map(|stamp| (id, stamp)).ok_or_else(|| bad(C, "a row frame has not been presented at decision quality"))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(C, "no cull run is open"))?;
    let board = cull.board.as_mut().ok_or_else(|| bad(C, "board is not open"))?;
    board.on_screen(&mut cull.run, stop);
    if continuous && !board.rows().iter().any(|row| row.stop == stop && row.on_screen) {
        return Err(bad(C, "row presentation is no longer current"));
    }
    if continuous && quality {
        cull.remember_board_window_stamps(&stamps);
    }
    board_state(cull, generation, &s.catalog)
}

fn protect_board_companions(catalog: &lightcraft_catalog::Catalog, cull: &cull_run::CullRun, commit: &mut lightcraft_cull::board::PageCommit) {
    // Board choices may include proposals and bracket defaults. Keep mixed
    // files independent here; a deliberately staged decision can unify them.
    for row in &mut commit.rows {
        if cull.implicit_protection(catalog, row.stop as usize) {
            row.left_out.append(&mut row.reject);
        }
        row.pick.retain(|key| {
            if crate::cull_run::mixed_file_marks(catalog, *key) {
                row.left_out.push(*key);
                false
            } else {
                true
            }
        });
        row.reject.retain(|key| {
            if !crate::cull_run::may_implicitly_reject(catalog, *key) {
                row.left_out.push(*key);
                false
            } else {
                true
            }
        });
    }
    commit.rows.retain(|row| {
        // If the only proposed keep was a conflicting exposure, there is
        // no confirmed keep to justify rejecting anything else in this row.
        if row.pick.is_empty() && row.also_kept.is_empty() {
            commit.left_alone.push(row.stop);
            false
        } else {
            true
        }
    });
    let changes: std::collections::HashSet<_> = commit.marks().map(|(key, _)| key).collect();
    commit.before.retain(|(key, _)| changes.contains(key));
}
fn board_commit(s: &mut Session, p: &Value) -> Result<Value> {
    context(s, p, "cull.board_commit")?;
    use lightcraft_cull::board::{Choice, plan};
    #[derive(serde::Deserialize)]
    struct RowChoice {
        stop: u32,
        keep: Vec<u64>,
    }
    let supplied = p.get("rows").and_then(Value::as_array).ok_or_else(|| bad("cull.boardCommit", "rows must list stop and keep IDs"))?;
    let materialized = s.cull_run.as_ref().and_then(|c| c.board.as_ref()).map_or(0, |b| b.rows().len());
    if supplied.len() > materialized {
        return Err(bad("cull.boardCommit", "rows exceed the current review board"));
    }
    let rows: Vec<RowChoice> =
        serde_json::from_value(Value::Array(supplied.clone())).map_err(|_| bad("cull.boardCommit", "rows must list stop and keep IDs"))?;
    s.sync_cull();
    if p.get("window").is_some() || s.cull_run.as_ref().is_some_and(cull_run::CullRun::window_board) {
        return Err(bad("cull.boardCommit", "continuous boards apply one current row; use cull.boardCommitRow"));
    }
    let quality = quality_required(s, p, "cull.boardCommit")?;
    s.end_interaction()?;
    let valid: std::collections::HashSet<_> = if quality {
        s.cull_run
            .as_ref()
            .and_then(|r| r.board.as_ref())
            .into_iter()
            .flat_map(|b| b.rows())
            .flat_map(|r| r.frames.iter().copied())
            .filter(|id| s.cull_seen_stamp(PhotoId(*id)).is_some())
            .collect()
    } else {
        Default::default()
    };
    let cursor = s.cull_cursor();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad("cull.boardCommit", "no cull run is open"))?;
    protect_board_recommendations(cull, &s.catalog);
    cull.board.as_mut().ok_or_else(|| bad("cull.boardCommit", "board is not open"))?.refresh(&cull.run);
    let board = cull.board.as_ref().ok_or_else(|| bad("cull.boardCommit", "board is not open"))?;
    if rows.len() > board.rows().len() {
        return Err(bad("cull.boardCommit", "rows exceed the current review board"));
    }
    let mut choices = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    let mut reauth_stop = None;
    for row in rows {
        if !used.insert(row.stop) {
            return Err(bad("cull.boardCommit", "duplicate stop"));
        }
        let seen = board
            .rows()
            .iter()
            .find(|r| r.stop == row.stop && r.on_screen)
            .ok_or_else(|| bad("cull.boardCommit", "a row was not fully seen or has changed"))?;
        if quality && seen.frames.iter().any(|id| !valid.contains(id)) {
            return Err(bad("cull.boardCommit", "a row frame is stale or was not presented at decision quality"));
        }
        if row.keep.iter().any(|key| !seen.frames.contains(key)) {
            return Err(bad("cull.boardCommit", "a keep is not in the displayed row"));
        }
        if cull.clock_scope_ticket_required(&s.catalog, row.stop as usize) && (!seen.chosen || seen.keep != row.keep) {
            return Err(bad("cull.boardCommit", "clock-protected rows need the current explicit keep choice"));
        }
        if reauth_stop.is_none() && cull.legacy_scope_reauth(&s.catalog, row.stop as usize) {
            reauth_stop = Some(row.stop);
        }
        choices.push(Choice { stop: row.stop, keep: row.keep });
    }
    if let Some(stop) = reauth_stop {
        require_legacy_exposure_ticket(cull, &s.catalog, stop, p, "cull.boardCommit")?;
    }
    let mut commit = plan(&cull.run, &choices);
    protect_board_companions(&s.catalog, cull, &mut commit);
    let changed = s.cull_flags(commit.marks(), "Commit review board")?;
    let Some(cull) = &mut s.cull_run else { return Err(bad("cull.boardCommit", "board closed")) };
    if let Some(board) = &mut cull.board {
        board.committed(&mut cull.run, &commit);
    }
    s.remember_cull_cursor(cursor, changed);
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad("cull.boardCommit", "board closed"))?;
    let mut result = board_state(cull, generation, &s.catalog)?;
    result["changed"] = json!(commit.marks().count());
    result["leftAlone"] = json!(commit.left_alone);
    Ok(result)
}
/// Validate the precise row currently painted, not a fresh plan supplied
/// by a caller. The same check runs again after end_interaction: completing
/// an in-flight image edit can retire a stamp or alter the presentation.
fn board_row_plan(s: &mut Session, p: &Value) -> Result<lightcraft_cull::board::PageCommit> {
    const C: &str = "cull.boardCommitRow";
    if !board_context(s, p, C)? {
        return Err(bad(C, "no continuous board is open"));
    }
    let stop = p.get("stop").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok()).ok_or_else(|| bad(C, "invalid stop"))?;
    let frames: Vec<u64> =
        serde_json::from_value(p.get("frames").cloned().unwrap_or(Value::Null)).map_err(|_| bad(C, "supply the displayed frames"))?;
    let keep: Vec<u64> =
        serde_json::from_value(p.get("keep").cloned().unwrap_or(Value::Null)).map_err(|_| bad(C, "supply the displayed keep IDs"))?;
    let quality = quality_required(s, p, C)?;
    let cull = s.cull_run.as_ref().ok_or_else(|| bad(C, "no cull run is open"))?;
    let board = cull.board.as_ref().ok_or_else(|| bad(C, "board is not open"))?;
    let row = board
        .rows()
        .iter()
        .find(|row| row.stop == stop && row.on_screen && row.frames == frames && row.keep == keep)
        .ok_or_else(|| bad(C, "the fully presented row or displayed keep has changed"))?;
    if quality
        && row.frames.iter().any(|key| {
            let id = PhotoId(*key);
            s.cull_seen_stamp(id).is_none_or(|stamp| cull.board_window_stamp(id) != Some(stamp))
        })
    {
        return Err(bad(C, "a row frame is stale or was not presented in this window at decision quality"));
    }
    let protected = cull.exposure_variation(&s.catalog, stop as usize);
    let clock = cull.clock_protection(&s.catalog, stop as usize);
    let required = cull.scope_ticket_required(&s.catalog, stop as usize);
    let ticket = required.then(|| cull.decision_scope_ticket(&s.catalog, stop as usize)).flatten();
    if required && (ticket.is_none() || p.get("protectionTicket").and_then(Value::as_str) != ticket.as_deref())
        || !required && p.get("protectionTicket").is_some_and(|v| !v.is_null())
    {
        return Err(bad(C, "the protected row belongs to a different presentation"));
    }
    if let Some(uncertain) = p.get("exposureProtectionUncertain")
        && uncertain.as_bool() != Some(cull.exposure_protection_uncertain(&s.catalog, stop as usize))
    {
        return Err(bad(C, "the displayed exposure protection changed"));
    }
    if let Some(expected) = p.get("exposureVariation")
        && expected.as_bool() != Some(protected)
    {
        return Err(bad(C, "the displayed exposure variation protection changed"));
    }
    if let Some(expected) = p.get("clockProtection")
        && expected != &json!(clock)
    {
        return Err(bad(C, "the displayed clock protection changed"));
    }
    board.plan_visible_row(&cull.run, stop).ok_or_else(|| bad(C, "nothing in this visible row can be committed"))
}

fn board_commit_row(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.boardCommitRow";
    board_row_plan(s, p)?;
    s.end_interaction()?;
    let mut commit = board_row_plan(s, p)?;
    protect_board_companions(&s.catalog, s.cull_run.as_ref().ok_or_else(|| bad(C, "board closed"))?, &mut commit);
    let cursor = s.cull_cursor();
    let changed = s.cull_flags(commit.marks(), "Commit review row")?;
    let generation = s.library_generation();
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(C, "board closed"))?;
    if let Some(board) = &mut cull.board {
        board.committed_in_place(&mut cull.run, &commit);
    }
    s.remember_cull_cursor(cursor, changed);
    let cull = s.cull_run.as_mut().ok_or_else(|| bad(C, "board closed"))?;
    let mut result = board_state(cull, generation, &s.catalog)?;
    result["changed"] = json!(commit.marks().count());
    result["leftAlone"] = json!(commit.left_alone);
    Ok(result)
}

fn refresh_stacks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cull.refreshStacks";
    context(s, p, C)?;
    s.sync_cull();
    if let Some(problem) = s.cull_run.as_ref().and_then(|run| run.refresh_stacks_problem()) {
        return Err(bad(C, problem));
    }
    s.refresh_cull_stacks()?;
    state(s, p)
}

fn hint(s: &mut Session, p: &Value, hint: lightcraft_catalog::StopHint) -> Result<Value> {
    let id = staged(s, p, "cull stack")?;
    let id = lightcraft_catalog::PhotoId(id);
    let cursor = s.cull_cursor();
    let changed = s.catalog.photo(id).is_some_and(|photo| photo.stop_hint != hint);
    if changed {
        s.commit("Change stack", Op::SetStopHint { id, hint })?;
        s.remember_cull_cursor(cursor, true);
        s.cull_restack();
    }
    state(s, p)
}

fn taste(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"report":s.cull_taste.report(),"habits":s.cull_taste.habits()}))
}
fn taste_reset(s: &mut Session, p: &Value) -> Result<Value> {
    s.cull_taste.forget();
    taste(s, p)
}
fn undo_last_info(s: &mut Session, _p: &Value) -> Result<Value> {
    s.sync_cull();
    Ok(match s.cull_undo_ticket() {
        Some((ticket, marks)) => json!({"available":true,"ticket":ticket,"marks":marks,"positionRestored":false}),
        None => json!({"available":false}),
    })
}
fn undo_last(s: &mut Session, p: &Value) -> Result<Value> {
    let ticket: cull_run::UndoTicket = serde_json::from_value(p.clone()).map_err(|_| bad("cull.undoLast", "supply the current exact undo ticket"))?;
    let count = s.cull_undo_last(ticket)?;
    Ok(json!({"marksRestored":count,"positionRestored":false}))
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            explicit_targets: true,
            ..cmd!(query "cull.start","Start cull run",[],None,"{ids?,id?,name?,restart?,observedOnly?:false,sourceOnly?:false}",always,start)
        },
        cmd!(read "cull.state","Cull run state",[],None,"{}",always,state),
        cmd!(read "cull.undoLastInfo","Last recoverable Review marks",[],None,"{} -> available, ticket, marks",always,undo_last_info),
        cmd!(query "cull.undoLast","Undo last review marks",[],None,"Exact ticket from cull.undoLastInfo (marks only, no position restoration)",has_run,undo_last),
        cmd!(query "cull.refreshStacks","Refresh discovered stacks",[],None,"{} — update existing run stacks without changing flags or adding photos",has_run,refresh_stacks),
        cmd!(query "cull.survey","Pump cull survey",[],None,"{visible?:[id],pause?:false,stopsAhead?:3} -> state, verdict, surveyActive, comparing",has_run,survey),
        cmd!(query "cull.presented","Acknowledge displayed cull picture",[],None,"{run,libraryGeneration,photo,stamp} -> decisionSeen (requires exact Decision/Full picture)",has_run,presented),
        cmd!(query "cull.nextStop","Next stop",[],None,"{}",has_run,|s,p|navigation(s,p,Run::next_stop)),
        cmd!(query "cull.previousStop","Previous stop",[],None,"{}",has_run,|s,p|navigation(s,p,Run::prev_stop)),
        cmd!(query "cull.nextFrame","Next frame",[],None,"{}",has_run,|s,p|navigation(s,p,Run::next_frame)),
        cmd!(query "cull.previousFrame","Previous frame",[],None,"{}",has_run,|s,p|navigation(s,p,Run::prev_frame)),
        cmd!(query "cull.go","Go to photo",[],None,"{photo?|stop?,frame?}",has_run,go),
        cmd!(query "cull.skip","Skip photo",[],None,"{}",has_run,skip),
        cmd!("cull.pick", "Pick photo", [], None, "{photo?,run?,libraryGeneration?,requireDecisionQuality?:false}", has_run, |s, p| decide(
            s,
            p,
            Mark::Pick,
            "Pick photo"
        )),
        cmd!("cull.reject", "Reject photo", [], None, "{photo?,run?,libraryGeneration?,requireDecisionQuality?:false}", has_run, |s, p| decide(
            s,
            p,
            Mark::Reject,
            "Reject photo"
        )),
        cmd!("cull.clear", "Clear flag", [], None, "{photo?,run?,libraryGeneration?,requireDecisionQuality?:false}", has_run, |s, p| decide(
            s,
            p,
            Mark::None,
            "Clear flag"
        )),
        cmd!("cull.rate", "Rate photo", [], None, "{photo?,rating,run?,libraryGeneration?,requireDecisionQuality?:false}", has_run, rate),
        cmd!("cull.label", "Label photo", [], None, "{photo?,label,run?,libraryGeneration?,requireDecisionQuality?:false}", has_run, label),
        cmd!(
            "cull.keep",
            "Keep comparison frame",
            [],
            None,
            "{left?|right?,run?,libraryGeneration?,requireDecisionQuality?:false,expectedPlan?}",
            has_run,
            keep
        ),
        cmd!(
            "cull.commit",
            "Commit stack",
            [],
            None,
            "{photo?,run?,libraryGeneration?,requireDecisionQuality?:false,expectedPlan?}",
            has_run,
            commit
        ),
        cmd!(query "cull.scope","What to show",[],None,"{scope?,fromStart?:false}",has_run,scope),
        cmd!(query "cull.option","Cull options",[],None,"{autoAdvance?,landOnBest?,plain?,observedOnly?}",has_run,option),
        cmd!(query "cull.board","Review board (legacy pages)",[],None,"{page?,rows?} -> legacyPresentationTicket when re-evaluated automatic trio needs current row authority",has_run,board),
        cmd!(query "cull.boardWindow","Continuous review board window",[],None,"{firstRow?,rows?:1..100,run?,libraryGeneration?} -> {firstRow,totalRows,window,run,libraryGeneration,rows}",has_run,board_window),
        cmd!(query "cull.boardToggle","Toggle a board keep",[],None,"{photo,run?,libraryGeneration?,window?,requireDecisionQuality?,legacyPresentationTicket?} (continuous requires run, generation, window; re-evaluated legacy row requires current ticket)",has_run,|s,p|board_choose(s,p,false)),
        cmd!(query "cull.boardKeepOnly","Keep this board photo",[],None,"{photo,run?,libraryGeneration?,window?,requireDecisionQuality?,legacyPresentationTicket?} (continuous requires run, generation, window; re-evaluated legacy row requires current ticket)",has_run,|s,p|board_choose(s,p,true)),
        cmd!(query "cull.boardSeen","Seen board row",[],None,"{stop,frames,run?,libraryGeneration?,window?,requireDecisionQuality?,legacyPresentationTicket?} (continuous requires run, generation, window; re-evaluated legacy row requires current ticket)",has_run,board_seen),
        cmd!(
            "cull.boardCommit",
            "Commit review board",
            [],
            None,
            "{rows:[{stop,keep}],run?,libraryGeneration?,requireDecisionQuality?:false,legacyPresentationTicket?} (re-evaluated legacy row requires current ticket)",
            has_run,
            board_commit
        ),
        cmd!(
            "cull.boardCommitRow",
            "Apply displayed review row in place",
            [],
            None,
            "{stop,frames,keep,run,libraryGeneration,window,requireDecisionQuality?}",
            has_run,
            board_commit_row
        ),
        cmd!("cull.splitStack", "Split stack", [], None, "{photo?}", has_run, |s, p| hint(s, p, lightcraft_catalog::StopHint::Break)),
        cmd!("cull.joinStack", "Join stack", [], None, "{photo?}", has_run, |s, p| hint(s, p, lightcraft_catalog::StopHint::Join)),
        cmd!(read "cull.taste","Cull taste",[],None,"{}",always,taste),
        cmd!(query "cull.tasteReset","Reset cull taste",[],None,"{}",always,taste_reset),
        cmd!(read "cull.summary","Cull summary",[],None,"{ids?}",always,summary),
    ]
}
