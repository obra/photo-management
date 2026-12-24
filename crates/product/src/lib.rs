//! What this program is called, in one place. Everything a person sees names it through here, from the
//! window title to the software tag of an exported file.
//!
//! It is a fork of LightCraft: crates, commands and file formats keep that name so upstream's fixes merge,
//! and [`UPSTREAM`] is how files LightCraft wrote are still recognised.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::borrow::Cow;

/// [`NAME`] as a literal, for `concat!` and other places a constant doesn't reach.
#[macro_export]
macro_rules! name {
    () => {
        "Teststrip"
    };
}

/// [`PROGRAM`] as a literal.
#[macro_export]
macro_rules! program {
    () => {
        "teststrip"
    };
}

/// [`CLI`] as a literal.
#[macro_export]
macro_rules! cli {
    () => {
        "teststrip-cli"
    };
}

/// [`ID`] as a literal.
#[macro_export]
macro_rules! id {
    () => {
        "org.teststrip.Teststrip"
    };
}

/// [`WEBSITE`] as a literal.
#[macro_export]
macro_rules! website {
    () => {
        "https://github.com/obra/photo-management"
    };
}

/// The app's name, as people read it.
pub const NAME: &str = name!();
/// The program this is a fork of: the name its interface texts are keyed by, and the software tag of the
/// files it wrote.
pub const UPSTREAM: &str = "LightCraft";
const UPSTREAM_CLI: &str = "lightcraft-cli";
/// The folder name of LightCraft's default library.
pub const UPSTREAM_LIBRARY: &str = "LightCraft Library";
/// The app's id with the desktop: window class, `.desktop` file, icon and bundle. The older Mac app of the
/// same name is `com.teststrip.app`, so this must stay another one.
pub const ID: &str = id!();
/// The desktop program's file name, without `.exe`.
pub const PROGRAM: &str = program!();
/// The command line program's file name, without `.exe`.
pub const CLI: &str = cli!();

/// The settings and cache folders' name on Windows.
pub const FOLDER_WINDOWS: &str = NAME;
/// The settings and cache folders' name on macOS. Not the app's name: `Application Support/Teststrip` holds
/// the catalog of the older Mac app.
pub const FOLDER_MACOS: &str = ID;
/// The settings and cache folders' name under `~/.config` and `~/.cache`.
pub const FOLDER_UNIX: &str = PROGRAM;

/// Where the app is developed: its source, documentation and issues.
pub const WEBSITE: &str = website!();
/// The user guide.
pub const HELP: &str = concat!(website!(), "/blob/main/docs/user/index.md");
/// Where problems are reported.
pub const ISSUES: &str = concat!(website!(), "/issues/new");
/// Where the app comes from, for About, `--version` and notices.
pub const CREDIT: &str = "Based on LightCraft by the ArtCraft team";

/// Whether a file's software tag says this app or LightCraft wrote it. Both sign what they write with their
/// name first ("LightCraft DNG 2").
pub fn wrote(software: &str) -> bool {
    let software = software.trim_start();
    software.starts_with(NAME) || software.starts_with(UPSTREAM)
}

/// Whether [`named`] changes `text`.
pub fn names_it(text: &str) -> bool {
    text.contains(UPSTREAM) || text.contains(UPSTREAM_CLI)
}

/// `text` with the app and its command line program called by their names: messages shared with LightCraft are
/// written, and translated, with "LightCraft" in them. A text that names neither is handed back as it is.
pub fn named(text: &str) -> Cow<'_, str> {
    if names_it(text) {
        Cow::Owned(text.replace(UPSTREAM, NAME).replace(UPSTREAM_CLI, CLI))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_either_program_wrote_are_recognised_and_others_are_not() {
        for ours in [NAME, UPSTREAM, "LightCraft DNG 2", " LightCraft"] {
            assert!(wrote(ours), "{ours:?}");
        }
        for other in ["", "Camera firmware 1.0", "Edited after LightCraft"] {
            assert!(!wrote(other), "{other:?}");
        }
    }

    #[test]
    fn a_shared_message_names_this_app_and_others_are_not_copied() {
        assert_eq!(named("LightCraft is closing"), format!("{NAME} is closing"));
        assert_eq!(named("Run lightcraft-cli mcp"), format!("Run {CLI} mcp"));
        assert!(matches!(named("Nothing to rename"), Cow::Borrowed("Nothing to rename")));
    }
}
