//! The project's own links (Help menu, About dialog).

use lightcraft_engine::product;

/// (UI command id, menu label, URL) for each link, in Help-menu order.
pub const LINKS: &[(&str, &str, &str)] =
    &[("app.help", "LightCraft Help", product::HELP), ("app.github", "LightCraft on GitHub", product::WEBSITE)];

/// The URL behind a link command id.
pub fn url_of(cmd: &str) -> Option<&'static str> {
    LINKS.iter().find(|(id, _, _)| *id == cmd).map(|(_, _, u)| *u)
}

/// Open `url` in the user's browser (through the host's `open_url` service).
pub fn open(app: &mut crate::LightcraftApp, url: &str) -> Result<serde_json::Value, String> {
    let open = app.services.open_url.as_mut().ok_or("can't open links here")?;
    open(url)?;
    Ok(serde_json::json!({ "url": url }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody who asks for help with this app is sent to LightCraft's people.
    #[test]
    fn every_link_leads_to_this_apps_own_repository() {
        for (id, label, url) in LINKS {
            assert!(url.starts_with(product::WEBSITE), "{id}: {url}");
            assert!(!label.is_empty());
            assert_eq!(url_of(id), Some(*url));
        }
        assert!(product::ISSUES.starts_with(product::WEBSITE));
    }
}
