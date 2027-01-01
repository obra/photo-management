//! Find Similar Photos in the app. The first search reads every photo of the library, which on the
//! UI thread left the window not responding for as long as that took: hours in a library of tens of
//! thousands of raws (issue #3468). The photos are read on a worker thread instead, under a row in
//! the activity stack that counts them and can stop. What was read before a stop is kept, so the
//! next search goes on from there.
//!
//! From a menu the command answers at once and says how it ended in a toast. A request from the
//! control channel (an agent, `mcp --connect`) gets the same `{photos}` as ever, when the search
//! ends; one that gave up waiting can ask again and is answered from what was read.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use lightcraft_engine::cmd::similar;
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::control::{self, Outcome};

/// The activity stack's label (the menu item's name, already translated).
pub const LABEL: &str = "Find Similar Photos";

/// How a search ended.
enum End {
    /// The command's answer.
    Found(Value),
    /// Nothing was asked of the view any more: why.
    Dropped(&'static str),
    Failed(String),
}

/// Negative retirement evidence only, not a complete host or view lease.
/// The wrapping workstation counter additionally records Archive coverage
/// and cross-workstation commands that preserve the local route.
#[derive(Clone, Copy)]
struct Presentation {
    route: Option<u64>,
    scope: Option<u64>,
    workstation_revision: u64,
    view: crate::state::ViewMode,
    workstation: crate::state::Workstation,
}

impl Presentation {
    fn capture(app: &LightcraftApp) -> Self {
        Self {
            route: app.host_route_mutation_revision(),
            scope: app.session.find_similar_presentation_revision(),
            workstation_revision: app.ui.workstation_revision,
            view: app.ui.view,
            workstation: app.ui.workstation(),
        }
    }

    fn retired(self, app: &LightcraftApp) -> bool {
        self.route.is_none()
            || self.scope.is_none()
            || app.host_route_mutation_revision() != self.route
            || app.session.find_similar_presentation_revision() != self.scope
            || app.ui.workstation_revision != self.workstation_revision
            || app.ui.view != self.view
            || app.ui.workstation() != self.workstation
    }
}

/// Complete on the UI thread. Successful same-library reads remain useful
/// even on retirement. Neither a stopped nor a retired presentation owns
/// an error notice, filter mutation or navigation.
fn finish(
    app: &mut LightcraftApp,
    library: u64,
    stopped: &AtomicBool,
    presentation: Option<Presentation>,
    search: &similar::Search,
    found: Result<Vec<similar::Signature>, String>,
) -> End {
    if app.session.library_generation() != library {
        return End::Dropped("another library was opened before the search ended");
    }
    let error = match found {
        Ok(found) => {
            similar::keep(&mut app.session, found);
            None
        }
        Err(e) => Some(e),
    };
    if stopped.load(Ordering::Relaxed) {
        return End::Dropped("the search was stopped");
    }
    if presentation.is_some_and(|p| p.retired(app)) {
        return End::Dropped("the presentation changed before the search ended");
    }
    if let Some(e) = error {
        return End::Failed(e);
    }
    match app.session.execute_fn("library.findSimilar", |s| similar::apply(s, search)) {
        Ok(answer) => End::Found(answer),
        Err(e) => End::Failed(e.to_string()),
    }
}

/// Start a search for `p`: `end` runs on the UI thread when it is over. How many contents it has to
/// read, or why it can't start.
fn start(
    app: &mut LightcraftApp,
    p: &Value,
    presents: bool,
    end: impl FnOnce(&mut LightcraftApp, &egui::Context, End) + Send + 'static,
) -> Result<usize, String> {
    similar::no_search_running(&app.session).map_err(|why| format!("library.findSimilar: {why}"))?;
    let (search, reads) = similar::plan(&mut app.session, p).map_err(|e| e.to_string())?;
    let count = reads.len();
    let library = app.session.library_generation();
    let presentation = presents.then(|| Presentation::capture(app));
    let cancel = Arc::new(AtomicBool::new(false));
    let (flag, stopped) = (cancel.clone(), cancel.clone());
    let work = move |task: lightcraft_engine::activity::TaskHandle| {
        let total = count as u64;
        task.progress(0, total);
        lightcraft_engine::guard::catch(LABEL, || similar::measure(reads, &flag, &|done| task.progress(done as u64, total)))
    };
    let done = move |app: &mut LightcraftApp, ctx: &egui::Context, found: Result<Vec<similar::Signature>, String>| {
        let ended = finish(app, library, &stopped, presentation, &search, found);
        end(app, ctx, ended);
    };
    crate::tasks::spawn_tracked(app, LABEL, similar::KIND, cancel, work, done)?;
    Ok(count)
}

fn result_toast(answer: &Value) -> String {
    let n = answer["photos"].as_array().map_or(0, Vec::len);
    let coverage = &answer["coverage"];
    if coverage["unit"] == "catalogItem"
        && let (Some(compared), Some(eligible)) = (coverage["compared"].as_u64(), coverage["eligible"].as_u64())
        && compared < eligible
    {
        return crate::i18n::tr_format!(
            "{n} matched · {compared}/{eligible} catalog items compared",
            n = n,
            compared = compared,
            eligible = eligible
        );
    }
    crate::i18n::tr_format!("{n} similar photo{} · View → Clear Filters to see all", if n == 1 { "" } else { "s" }, n = n)
}

/// `library.findSimilar` from a menu: start reading → `{background: true, count}`. The grid shows
/// what it found, and a toast says how many, including incomplete coverage.
pub fn command(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let count = start(app, p, true, |app, ctx, end| match end {
        End::Found(answer) => {
            app.ui.view = app.ui.grid();
            app.toast(ctx, result_toast(&answer));
        }
        // (whoever stopped it knows; a search of another library has nothing to say about this one)
        End::Dropped(_) => {}
        End::Failed(e) => app.toast(ctx, e),
    })?;
    Ok(json!({"background": true, "count": count}))
}

/// `library.findSimilar` from the control channel: `reply` gets the command's answer when the search
/// ends, and the view stays where the agent left it.
pub fn ask(app: &mut LightcraftApp, p: &Value, reply: Sender<Value>) -> Outcome {
    let presents = p.get("filter").and_then(Value::as_bool).unwrap_or(true);
    let started = start(app, p, presents, move |_, _, end| {
        let answer = match end {
            End::Found(answer) => control::success(answer),
            End::Dropped(why) => control::failure(format!("library.findSimilar: {why}")),
            End::Failed(e) => control::failure(e),
        };
        // (a caller that gave up has no one to send to; what was read stays known for its next request)
        let _ = reply.send(answer);
    });
    match started {
        Ok(_) => Outcome::Later,
        Err(e) => Outcome::Done(control::failure(e)),
    }
}

/// Another library was opened: stop a search of the one before, which has nothing left to find (it
/// could go on reading for hours). Its row goes when the photo being read is done.
pub fn library_changed(app: &LightcraftApp) {
    for row in app.session.activity.list().into_iter().filter(|r| r.kind == similar::KIND) {
        // (a row that has just ended can't be stopped: nothing to do)
        let _ = app.session.activity.cancel(row.id);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn incomplete_comparison_is_not_presented_as_an_exhaustive_result() {
        let answer = json!({"photos": [{"id": 1, "similarity": 1.0}], "coverage": {"scope": "library", "unit": "catalogItem", "eligible": 3, "compared": 2, "unavailable": 1}});
        let text = result_toast(&answer);
        assert!(text.contains("2/3 catalog items compared"), "{text}");
        let full = json!({"photos": [{"id": 1, "similarity": 1.0}], "coverage": {"scope": "library", "unit": "catalogItem", "eligible": 3, "compared": 3, "unavailable": 0}});
        let text = result_toast(&full);
        assert!(!text.contains("compared"), "{text}");
        assert!(text.contains("Clear Filters"), "{text}");
    }

    /// The loader fixture reports a failed photo inside signature_of,
    /// rather than escaping the outer worker guard. Exercise that actual
    /// completion boundary directly with an outer error, not a fake worker.
    #[test]
    fn stopped_or_retired_outer_worker_error_is_not_a_failure_notice() {
        let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Default::default());
        let id = app.session.catalog.photos().next().unwrap().id;
        let (search, _) = similar::plan(&mut app.session, &json!({"id": id.0})).unwrap();
        app.present_route(crate::state::ViewMode::Detail);
        let presentation = Presentation::capture(&app);
        let library = app.session.library_generation();
        let filter = app.session.filter.clone();
        let signatures = app.session.signatures.len();
        let stop = AtomicBool::new(false);
        let failure = || Err("outer worker error".to_owned());
        assert!(matches!(finish(&mut app, library, &stop, Some(presentation), &search, failure()), End::Failed(e) if e == "outer worker error"));
        stop.store(true, Ordering::Relaxed);
        assert!(matches!(finish(&mut app, library, &stop, Some(presentation), &search, failure()), End::Dropped("the search was stopped")));
        stop.store(false, Ordering::Relaxed);
        app.present_route(crate::state::ViewMode::Compare);
        app.present_route(crate::state::ViewMode::Detail);
        assert!(matches!(
            finish(&mut app, library, &stop, Some(presentation), &search, failure()),
            End::Dropped("the presentation changed before the search ended")
        ));
        assert!(matches!(finish(&mut app, library, &stop, None, &search, failure()), End::Failed(e) if e == "outer worker error"));
        assert_eq!(app.session.filter, filter);
        assert_eq!(app.ui.view, crate::state::ViewMode::Detail);
        assert_eq!(app.session.signatures.len(), signatures);
    }
}
