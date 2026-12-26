//! What this program is called and where its things live ([`lightcraft_product`]), and the library of the app it is
//! a fork of.

use std::path::{Path, PathBuf};

pub use lightcraft_product::{
    CLI, CREDIT, FOLDER_MACOS, FOLDER_UNIX, FOLDER_WINDOWS, HELP, ID, ISSUES, NAME, PROGRAM, UPSTREAM, UPSTREAM_LIBRARY, WEBSITE, cli, id, name,
    named, names_it, program, website, wrote,
};

use crate::library;

/// LightCraft's library in its default place, for someone who has none here yet: the host can offer to open it.
/// Opening it upgrades it (the files it was are kept beside it), so that is the person's choice and nothing here
/// touches it. `None` once this app has a library in its own default place, or when either place is unclear.
pub fn other_library() -> Option<PathBuf> {
    if crate::config::profile_root().is_some() || library::library_override().is_some() {
        return None;
    }
    let ours = library::default_dir_named(library::DEFAULT_NAME)?;
    let theirs = library::default_dir_named(UPSTREAM_LIBRARY)?;
    offered(&ours, theirs)
}

fn offered(ours: &Path, theirs: PathBuf) -> Option<PathBuf> {
    let nothing_here = matches!(library::library_state(ours), Ok(false));
    (nothing_here && matches!(library::library_state(&theirs), Ok(true))).then_some(theirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lightcraft_library_is_offered_only_until_there_is_one_here() {
        let root = std::env::temp_dir().join(format!("teststrip-other-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (ours, theirs) = (root.join("ours"), root.join("theirs"));
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        assert_eq!(offered(&ours, theirs.clone()), None, "an empty folder is no library");
        std::fs::write(theirs.join(lightcraft_catalog::journal::SNAPSHOT), b"").unwrap();
        assert_eq!(offered(&ours, theirs.clone()), Some(theirs.clone()));
        assert_eq!(offered(&root.join("not made yet"), theirs.clone()), Some(theirs.clone()));
        std::fs::write(ours.join(lightcraft_catalog::journal::LOG), b"").unwrap();
        assert_eq!(offered(&ours, theirs), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
