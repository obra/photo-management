//! This app's `craft-nightly` profile specification and extra security-fence roots.

use std::ffi::OsString;
use std::path::PathBuf;

use craft_nightly::AppProfileSpec;
use lightcraft_engine::config::PORTABLE_MARKERS;
use lightcraft_engine::library::DEFAULT_NAME;
use lightcraft_engine::product::{self, FOLDER_MACOS, ID, NAME, PROGRAM, UPSTREAM, UPSTREAM_LIBRARY};

pub const APP_ID: &str = PROGRAM;

/// What names the settings folder or the library in the environment, under this app's name and LightCraft's.
const PLACES_IN_ENV: [&str; 4] = ["TESTSTRIP_CONFIG_DIR", "TESTSTRIP_LIBRARY", "LIGHTCRAFT_CONFIG_DIR", "LIGHTCRAFT_LIBRARY"];
/// The default libraries a Nightly profile must never open: this app's, and an installed LightCraft's.
const LIBRARIES: [&str; 2] = [DEFAULT_NAME, UPSTREAM_LIBRARY];

pub const PROFILE_FOLDERS: [&str; 9] =
    ["Library", "logs", "slideshow-templates", "lensfun", "models", "denoise-models", "defringe-models", "geonames", "camera-profiles"];

#[cfg(target_os = "macos")]
const BUNDLE: &str = concat!(product::name!(), ".app");

/// Builds the `craft-nightly` isolation specification using the current process environment.
pub fn app_profile_spec() -> AppProfileSpec {
    app_profile_spec_with(|key| std::env::var_os(key), lightcraft_engine::library::pictures_folder())
}

/// The specification for the environment `env`, whose Pictures folder (as the desktop names it,
/// `lightcraft_engine::library::pictures_folder`) is `pictures`.
pub(crate) fn app_profile_spec_with(env: impl Fn(&str) -> Option<OsString>, pictures: Option<PathBuf>) -> AppProfileSpec {
    AppProfileSpec {
        app_id: APP_ID,
        display_name: NAME,
        stable_dir_names: &[NAME, PROGRAM, FOLDER_MACOS, UPSTREAM, "lightcraft"],
        stable_package_id: ID,
        nightly_package_id: concat!(product::id!(), ".nightly"),
        profile_root_env: None,
        forbidden_env_vars: &PLACES_IN_ENV,
        portable_markers: &PORTABLE_MARKERS,
        folder_only_entries: &PROFILE_FOLDERS,
        extra_forbidden_roots: extra_forbidden_roots_with(&env, pictures),
    }
}

fn non_empty_abs(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    let value = env(key)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn extra_forbidden_roots_with(env: &impl Fn(&str) -> Option<OsString>, pictures: Option<PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();

    #[cfg(target_os = "windows")]
    {
        // The MSI's default per-machine folder (teststrip.wxs); a per-user install goes under
        // Programs, and a custom folder is fenced by `craft-nightly` via the executable directory.
        if let Some(local) = non_empty_abs(env, "LOCALAPPDATA") {
            roots.push(local.join("Programs").join(NAME));
        }
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = non_empty_abs(env, key) {
                roots.push(base.join(NAME));
            }
        }
        // (from HOME when USERPROFILE isn't set, as Stable finds it: `library::default_dir`)
        if let Some(home) = non_empty_abs(env, "USERPROFILE").or_else(|| non_empty_abs(env, "HOME")) {
            roots.extend(LIBRARIES.map(|name| home.join("Pictures").join(name)));
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.extend(["/usr/bin", "/usr/local/bin", "/opt"].map(|dir| PathBuf::from(dir).join(PROGRAM)));
        if let Some(home) = non_empty_abs(env, "HOME") {
            // The stable Flatpak keeps its data in its own per-app folder.
            roots.push(home.join(".var/app").join(ID));
            // Stable's default library, and LightCraft's (`lightcraft_engine::library::default_dir`).
            roots.extend(LIBRARIES.map(|name| home.join("Pictures").join(name)));
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = non_empty_abs(env, "HOME") {
            let library = home.join("Library");
            roots.push(library.join(format!("Preferences/{ID}.plist")));
            roots.push(library.join(format!("Saved Application State/{ID}.savedState")));
            roots.push(home.join("Applications").join(BUNDLE));
            roots.extend(LIBRARIES.map(|name| home.join("Pictures").join(name)));
        }
        roots.push(PathBuf::from("/Applications").join(BUNDLE));
    }

    // Stable's default library in the desktop's Pictures folder too, when that is another folder
    // (translated or moved, issue #6044): the one in ~/Pictures above stays Stable's while it is there
    #[cfg(any(unix, target_os = "windows"))]
    for library in LIBRARIES.iter().filter_map(|name| Some(pictures.as_ref()?.join(name))).filter(|l| l.is_absolute()) {
        if !roots.contains(&library) {
            roots.push(library);
        }
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    let _ = (env, pictures);

    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_nightly::{ProfileError, validate_and_prepare_root};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = loop {
                let candidate = std::env::temp_dir().join(format!(
                    "lightcraft-profile-spec-{label}-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match std::fs::create_dir(&candidate) {
                    Ok(()) => break std::fs::canonicalize(candidate).unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("cannot create temp dir: {error}"),
                }
            };
            Self(root)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_nightly_profile_is_fenced_off_from_this_app_and_from_lightcraft() {
        let mut env = BTreeMap::<String, OsString>::new();
        let fake_home = if cfg!(windows) { PathBuf::from(r"C:\Users\Skylar") } else { PathBuf::from("/home/skylar") };
        env.insert("HOME".into(), fake_home.clone().into_os_string());
        env.insert("USERPROFILE".into(), fake_home.clone().into_os_string());
        env.insert("LOCALAPPDATA".into(), fake_home.join("AppData").join("Local").into_os_string());
        env.insert("ProgramFiles".into(), PathBuf::from(r"C:\Program Files").into_os_string());

        let translated = fake_home.join("Afbeeldingen");
        let spec = app_profile_spec_with(|key| env.get(key).cloned(), Some(translated.clone()));
        assert_ne!(spec.stable_package_id, spec.nightly_package_id);
        assert_eq!(spec.profile_root_env, None);
        for name in [NAME, PROGRAM, FOLDER_MACOS, "LightCraft", "lightcraft"] {
            assert!(spec.stable_dir_names.contains(&name), "{name}: a settings folder of ours or LightCraft's");
        }
        for name in ["TESTSTRIP_CONFIG_DIR", "TESTSTRIP_LIBRARY", "LIGHTCRAFT_CONFIG_DIR", "LIGHTCRAFT_LIBRARY"] {
            assert!(spec.forbidden_env_vars.contains(&name), "{name}");
        }
        assert_eq!(spec.portable_markers, &PORTABLE_MARKERS);
        assert_eq!(spec.folder_only_entries, &PROFILE_FOLDERS);
        for pictures in [&fake_home.join("Pictures"), &translated] {
            for name in LIBRARIES {
                assert!(
                    spec.extra_forbidden_roots.contains(&pictures.join(name)),
                    "default libraries must be fenced, in a translated Pictures folder too: {:?}",
                    spec.extra_forbidden_roots
                );
            }
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert!(spec.extra_forbidden_roots.contains(&fake_home.join(".var/app").join(ID)));
            assert!(spec.extra_forbidden_roots.contains(&PathBuf::from("/opt").join(PROGRAM)));
        }

        #[cfg(target_os = "macos")]
        {
            assert!(spec.extra_forbidden_roots.contains(&fake_home.join(format!("Library/Preferences/{ID}.plist"))));
            assert!(spec.extra_forbidden_roots.contains(&fake_home.join(format!("Library/Saved Application State/{ID}.savedState"))));
            assert!(spec.extra_forbidden_roots.contains(&PathBuf::from("/Applications").join(BUNDLE)));
        }

        #[cfg(target_os = "windows")]
        {
            assert!(spec.extra_forbidden_roots.contains(&fake_home.join("AppData").join("Local").join("Programs").join(NAME)));
            assert!(spec.extra_forbidden_roots.contains(&PathBuf::from(r"C:\Program Files").join(NAME)));
        }
    }

    #[test]
    fn nightly_profile_reopens_after_saving_settings_and_session_state() {
        let tmp = TempDir::new("reopen");
        let private = tmp.0.join("nightly-profile");
        let spec = app_profile_spec();
        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        for name in ["ui.json", "nightly-session.lock", "nightly-session.json"] {
            std::fs::write(private.join(name), b"saved profile data").unwrap();
        }
        for name in PROFILE_FOLDERS {
            std::fs::create_dir(private.join(name)).unwrap();
        }
        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        for name in ["ui.json", "nightly-session.lock", "nightly-session.json"] {
            assert_eq!(std::fs::read(private.join(name)).unwrap(), b"saved profile data");
        }
        assert!(PROFILE_FOLDERS.iter().all(|name| private.join(name).is_dir()));
    }

    #[test]
    fn failed_profile_preparation_does_not_start_with_stable() {
        let tmp = TempDir::new("file-root");
        let root = tmp.0.join("not-a-directory");
        std::fs::write(&root, b"an ordinary file").unwrap();
        let argv = craft_nightly::launch_arguments(&root, &[]);
        let result = crate::launch_profile::prepare(craft_nightly::BuildFlavor::NightlyV1, argv);
        assert!(matches!(result, Err(ProfileError::NotADirectory(_))));
        assert_eq!(std::fs::read(&root).unwrap(), b"an ordinary file");
    }

    #[test]
    fn validate_and_prepare_root_enforces_folder_only_and_extra_forbidden_roots() {
        if PLACES_IN_ENV.iter().any(|name| std::env::var_os(name).is_some()) {
            return;
        }
        let tmp = TempDir::new("validate");
        let forbidden = tmp.0.join("Pictures").join(DEFAULT_NAME);
        let mut spec = app_profile_spec();
        spec.extra_forbidden_roots.push(forbidden.clone());

        let overlap = validate_and_prepare_root(&forbidden.join("nightly"), &spec);
        assert!(matches!(overlap, Err(ProfileError::ForbiddenRootOverlap { .. })));
        assert!(!forbidden.exists());

        let private = tmp.0.join("nightly-profile");
        let prepared = validate_and_prepare_root(&private, &spec).unwrap();
        assert_eq!(prepared, private);

        std::fs::write(prepared.join("Library"), b"not a directory").unwrap();
        let bad_entry = validate_and_prepare_root(&prepared, &spec);
        assert!(matches!(bad_entry, Err(ProfileError::ExpectedDirectoryEntry(_))));
    }
}
