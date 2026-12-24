//! The Flatpak built from source and the one repackaged from a release must be allowed the same things: the network
//! (map tiles, the optional mask model) and starting another program of the host (Edit in).
fn finish_args(manifest: &str) -> Vec<&str> {
    manifest
        .split("finish-args:")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with(' ') || line.starts_with('#'))
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(|arg| arg.trim_matches(['\'', '"']))
        .collect()
}

#[test]
fn both_flatpaks_have_the_permissions_the_app_uses() {
    let manifests = [
        include_str!("../../../packaging/linux/flatpak/org.teststrip.Teststrip.bundle.yml"),
        include_str!("../../../packaging/linux/flatpak/org.teststrip.Teststrip.yml"),
    ];
    let args = manifests.map(finish_args);
    assert_eq!(args[0], args[1], "source and release permissions must agree");
    for permissions in args {
        for required in ["--share=network", "--talk-name=org.freedesktop.Flatpak"] {
            assert!(permissions.contains(&required), "missing permission: {required}");
        }
    }
}
