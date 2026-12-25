//! Issue #3689: links asked of the framework (its `Link`s, About's) go through its request queue and links asked of
//! egui through `egui::Context::open_url`, which the desktop build's eframe can't act on (no egui link opener
//! compiled in). The app hands both to the host's `open_url`, as it does its own.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use craft::ui::runtime::open::{OpenRequest, request_open};
use lightcraft_engine::product;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

/// A headless app whose host `open_url` records each URL and answers with `answer`.
fn app_with_host(answer: Result<(), String>) -> (Headless, Arc<Mutex<Vec<String>>>) {
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = opened.clone();
    let services = Services {
        png: None,
        open_url: Some(Box::new(move |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            answer.clone()
        })),
        ..Default::default()
    };
    let mut h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::new(), services), [1200.0, 800.0], 1.0);
    h.settle(Duration::from_secs(60));
    (h, opened)
}

#[test]
fn links_of_the_framework_and_of_egui_open_through_the_host_once_each() {
    let (mut h, opened) = app_with_host(Ok(()));
    request_open(&h.view.ctx, OpenRequest::url(product::HELP, true));
    h.view.ctx.open_url(egui::OpenUrl::new_tab(product::WEBSITE));
    for _ in 0..3 {
        h.step();
    }
    let mut opened = opened.lock().unwrap().clone();
    opened.sort();
    assert_eq!(opened, [product::WEBSITE, product::HELP]);
}

/// A link the host couldn't open says so, with the link and the host's reason.
#[test]
fn a_link_the_host_cant_open_shows_an_error() {
    let (mut h, opened) = app_with_host(Err("no browser".into()));
    request_open(&h.view.ctx, OpenRequest::url(product::HELP, true));
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(opened.lock().unwrap().len(), 1);
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(toast.contains(product::HELP) && toast.contains("no browser"), "{toast:?}");
}
