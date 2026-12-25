//! Search explanations and completions from the real catalog parser. Suggestions
//! are computed on a snapshot worker; the text field never waits on a query.
use crate::{
    LightcraftApp,
    i18n::{tr, tr_format},
};
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _};
use lightcraft_catalog::search::{Completion, Reading, TokenKind};
use serde_json::json;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    library: u64,
    revision: u64,
    text: String,
}
struct Answer {
    reading: Reading,
    completions: Vec<Completion>,
}
#[derive(Default)]
pub(crate) struct State {
    key: Option<Key>,
    answer: Option<Answer>,
    #[cfg(not(target_arch = "wasm32"))]
    job: Option<(Key, std::sync::mpsc::Receiver<Answer>)>,
    #[cfg(not(target_arch = "wasm32"))]
    due: f64,
    recent: Vec<String>,
}
pub(crate) fn remember(app: &mut LightcraftApp) {
    let text = app.ui.search.trim();
    if text.is_empty() {
        return;
    }
    app.search_assist.recent.retain(|s| s != text);
    app.search_assist.recent.insert(0, text.to_owned());
    app.search_assist.recent.truncate(8);
}
fn replace_span(text: &str, start: usize, end: usize, replacement: &str) -> Option<String> {
    let a = text.get(..start)?;
    let b = text.get(end..)?;
    if start > end {
        return None;
    }
    Some(format!("{a}{replacement}{b}").trim().to_owned())
}
fn simple_conjunction(reading: &Reading) -> bool {
    reading.problems.is_empty() && reading.tokens.iter().all(|t| matches!(t.kind, TokenKind::Text | TokenKind::Mark | TokenKind::Field))
}
#[cfg(not(target_arch = "wasm32"))]
fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    use std::sync::mpsc::{self, TryRecvError};
    let key = Key { library: app.session.library_generation(), revision: app.session.catalog.revision, text: app.ui.search.clone() };
    let now = ctx.input(|i| i.time);
    if app.search_assist.key.as_ref() != Some(&key) {
        app.search_assist.key = Some(key.clone());
        app.search_assist.answer = None;
        app.search_assist.due = now + 0.12;
    }
    if let Some((asked, rx)) = app.search_assist.job.take() {
        match rx.try_recv() {
            Ok(answer) if asked == key => app.search_assist.answer = Some(answer),
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                app.search_assist.job = Some((asked, rx));
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
                return;
            }
            Err(TryRecvError::Disconnected) => {}
        }
    }
    if app.search_assist.answer.is_some() {
        return;
    }
    if now < app.search_assist.due {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
        return;
    }
    let catalog = app.session.catalog.clone();
    let text = key.text.clone();
    let focused = crate::text_field::focused(ctx, "field:search");
    let (tx, rx) = mpsc::channel();
    let repaint = ctx.clone();
    if std::thread::Builder::new()
        .name("search-completion".into())
        .spawn(move || {
            let reading = catalog.read_search(&text);
            // The visible suggestions are explicitly for the last term; editing
            // earlier terms remains normal text editing rather than guessing a caret.
            let completions = if focused { catalog.complete_search(&text, text.len(), 7) } else { Vec::new() };
            let _ = tx.send(Answer { reading, completions });
            repaint.request_repaint();
        })
        .is_ok()
    {
        app.search_assist.job = Some((key, rx));
    }
}
#[cfg(target_arch = "wasm32")]
fn poll(app: &mut LightcraftApp, _: &egui::Context) {
    // Reading is parser-only; suggestions that scan the library aren't run in
    // browser paint. The native worker supplies counted completions.
    let key = Key { library: app.session.library_generation(), revision: app.session.catalog.revision, text: app.ui.search.clone() };
    if app.search_assist.key.as_ref() != Some(&key) {
        app.search_assist.answer = Some(Answer { reading: app.session.catalog.read_search(&key.text), completions: Vec::new() });
        app.search_assist.key = Some(key);
    }
}
fn chip(ui: &mut egui::Ui, id: &str, label: &str, tip: &str) -> bool {
    let shown = Button::new(label).id_salt(id).tooltip(tip).variant(craft::theme::Variant::GHOST).show(ui);
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        crate::widgets::register_response(id, shown.response.rect, &shown.response);
        shown.clicked()
    } else {
        false
    }
}
pub(crate) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let focused = crate::text_field::focused(ui.ctx(), "field:search");
    let text = app.ui.search.clone();
    if text.is_empty() && !focused {
        return;
    }
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        poll(app, ui.ctx());
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut replace = None;
    egui::Panel::top("search-assistance").frame(egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| {
        if let Some(answer) = &app.search_assist.answer {
            if !text.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&answer.reading.description);
                    // Removing one operand in an OR or parenthesized expression
                    // can silently change the logic. Chips remove only from a
                    // simple conjunction; complex expressions remain editable.
                    if simple_conjunction(&answer.reading) {
                        for (i, token) in answer.reading.tokens.iter().take(24).enumerate() {
                            if let Some(label) = text.get(token.start..token.end) {
                                let id = format!("search:remove:{i}");
                                if chip(ui, &id, &format!("{label} ×"), &tr_format!("Remove {term}", term = label)) {
                                    replace = replace_span(&text, token.start, token.end, "");
                                }
                            }
                        }
                    } else if chip(ui, "search:clear", tr("Clear search"), tr("Clear the whole expression")) {
                        replace = Some(String::new());
                    }
                });
            }
            if focused && !answer.completions.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Complete the last term (library matches)"));
                    for (i, c) in answer.completions.iter().enumerate() {
                        let label = if let Some(n) = c.count { format!("{} ({n})", c.label) } else { c.label.clone() };
                        if chip(ui, &format!("search:complete:{i}"), &label, &c.insert) {
                            replace = replace_span(&text, c.start, c.end, &c.insert);
                        }
                    }
                });
            }
        } else if focused {
            ui.label(tr("Looking up search suggestions…"));
        }
        if focused && text.is_empty() && !app.search_assist.recent.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Recent searches"));
                for (i, recent) in app.search_assist.recent.iter().enumerate() {
                    if chip(ui, &format!("search:recent:{i}"), recent, tr("Use this recent search")) {
                        replace = Some(recent.clone());
                    }
                }
            });
        }
    });
    if let Some(next) = replace
        && let Err(e) = app.run("library.filter", json!({"text":next}))
    {
        app.toast_error(ui.ctx(), e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removing_unicode_term_keeps_other_terms_and_complex_expressions_are_not_chips() {
        let cat = lightcraft_catalog::Catalog::default();
        let text = "picks café -keyword:Travel";
        let reading = cat.read_search(text);
        assert!(simple_conjunction(&reading));
        let term = &reading.tokens[1];
        assert_eq!(replace_span(text, term.start, term.end, "").unwrap().split_whitespace().collect::<Vec<_>>(), vec!["picks", "-keyword:Travel"]);
        assert!(!simple_conjunction(&cat.read_search("picks OR rejects")));
        assert!(replace_span("café", 4, 5, "").is_none());
    }
}
