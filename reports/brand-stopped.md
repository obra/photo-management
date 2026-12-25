# brand: where it stopped

An audit of the branch `paused/brand`, made on 25 December 2026 without changing it.

Teststrip is a photo manager forked from LightCraft, a pure-Rust photo library and raw developer. The "brand" part gives the fork its own name, settings folders, library folder, icon and packages, removes upstream's updater and links, and stops automatic culling from changing flags a person set. The code is nearly complete: all five spec items are implemented on branch paused/brand, which has the same files as the audited commit 545ce5219 plus one empty marker commit. At that commit the workspace, wasm target, clippy without test code, layers, assets, roots, parity and every test I ran pass, including the welcome-tour test that failed for the author. I ran 331 of the 4,609 interface unit tests and about a quarter of the engine's, so the full suites are still unconfirmed at the final commit. Nobody has reviewed it, no Windows, macOS or package build was made, and a few visible upstream leftovers remain; the ones to fix first are the Windows SAM 3 installer, the ArtCraft agent folder and one wrong error message.

## Done

- Spec 1, one product module: new crate lightcraft-product holds the name, app id org.teststrip.Teststrip, program and folder names, website and credit line (crates/product/src/lib.rs), re-exported as lightcraft_engine::product (crates/engine/src/product.rs)
- Spec 1, names in every language: 'LightCraft' becomes 'Teststrip' when a text is looked up, so translation keys stay as upstream's (crates/ui-egui/src/i18n.rs; test every_message_calls_the_app_by_its_own_name in crates/ui-egui/src/i18n/tests.rs passes)
- Spec 1, command line and MCP: help, version, lock owner note and MCP server name say Teststrip, with the credit line (apps/lightcraft-cli/src/main.rs, crates/mcp/src/live.rs); confirmed by running teststrip-cli
- Spec 1, exported files: JPEG, TIFF and PNG carry Teststrip as software, xmp:CreatorTool and XMP toolkit; DNG says 'Teststrip DNG 2' (crates/raw/src/dngwrite.rs); files written by LightCraft are still recognised (crates/engine/src/files/probe.rs). The XMP namespace http://ns.lightcraft.app/lc/1.0/ is kept on purpose because it is a file format
- Spec 2, own folders: settings, cache, portable folder and default library 'Teststrip Library' are separate from LightCraft's; TESTSTRIP_CONFIG_DIR is read first, then LIGHTCRAFT_CONFIG_DIR (crates/engine/src/config.rs, crates/engine/src/library.rs). A traced CLI run touched only ~/.config/teststrip and nothing of LightCraft's
- Spec 2, offer of an existing LightCraft library on first start: product::other_library() and a notice that adds it to File > Open Recent Library without opening it (crates/engine/src/product.rs, crates/ui-egui/src/panels/notices.rs, apps/lightcraft/src/session.rs; test another_apps_library_is_offered_and_left_alone in crates/ui-egui/src/tests/switch_library.rs passes)
- Spec 2, existing LightCraft libraries still open: a library with a LightCraft v30 header opens, is upgraded to format 1001, keeps its rating and pick, and leaves a backup catalog.snap.v30-3 (crates/catalog/src/lib.rs, crates/catalog/src/journal.rs). The test library was made by this build with a rewritten header, not by a real LightCraft
- Spec 2, program names: teststrip and teststrip-cli; the cargo packages keep their lightcraft- names (apps/lightcraft/Cargo.toml, apps/lightcraft-cli/Cargo.toml)
- Spec 3, updater removed: dialog, setting, --no-update-check option and the direct craft-update dependency are gone (crates/ui-egui/Cargo.toml, apps/lightcraft/src/launch.rs). craft-update stays in Cargo.lock only because the shared framework crate craft needs it
- Spec 3, links: only this repository's help and GitHub pages; Discord, website, feedback and ArtCraft links and marks removed; bug reports go to this repository; map and download requests identify as Teststrip (crates/ui-egui/src/links.rs)
- Spec 3, icon: original five-band test strip with all sizes, ico and icns, readable at 16 px, provenance recorded (assets/app-icon/teststrip.svg, assets/app-icon/README.md, assets/ATTRIBUTION.md)
- Spec 3, packaging: own ids and names for Linux, Flatpak, Windows (new UpgradeCode), macOS, Nix, FreeBSD and web; nightly packaging removed (packaging/, docs/releasing.md)
- Spec 4, photo.analyze never overwrites a flag a person set; picking and rejecting are off unless asked for, and the dialog defaults follow (crates/engine/src/cmd/cull.rs; checked by the helper flags_a_person_set_survive_culling, called from an assisted_culling test in crates/engine/src/tests/import.rs, and by crates/ui-egui/src/dialogs/cull_wave110_tests.rs)
- Spec 5, dark theme by default: it already was the default, so no change was needed (crates/ui-egui/src/state/settings.rs)
- Licences and credit: LICENSE-MIT and LICENSE-APACHE are unchanged from upstream; NOTICE keeps upstream's copyright line and third-party notices; About credits LightCraft by the ArtCraft team and keeps the contributors list (NOTICE, docs/contributors.md, crates/ui-egui/src/dialogs.rs)
- CI: one plain Linux workflow (.github/workflows/ci.yml), done earlier on the main line; AGENTS.md describes it

## Not done

- Full test suites at the final commit, which the spec asked for at the end: only 331 of 4,609 ui-egui unit tests and 1,010 of 4,076 engine unit tests were run at 545ce5219. The author ran both suites on earlier commits, where the one ui-egui failure was the welcome-tour test that now passes
- Final screenshots in shots/brand: the 'after' pictures of the main window, About and Settings exist only in $WORK/tmp/brand/after/; shots/brand/ holds only the 'before' pictures and icon-sizes.png. The after picture of What's New shows an older wording than the code
- Everything a person sees says Teststrip: not yet true for the MCP agent folder (Documents/ArtCraft/Agents), tools/install-sam3.ps1, some docs (ROADMAP.md, docs/architecture.md, docs/web.md) and command docs that name LIGHTCRAFT_* variables; see defects
- Windows, macOS and package builds (MSI, DMG, Flatpak, nfpm, Nix, FreeBSD) were never made with the new names; only the identity check script, shell syntax and Flatpak generator tests were run
- Review: none was done
- docs/design.md section 9 names only lightcraft_engine::product::NAME and does not mention the new lightcraft-product crate (AGENTS.md does)

## Open defects and doubts

- tools/install-sam3.ps1 was not renamed although the .sh was: on Windows it installs the SAM 3 model into %APPDATA%\LightCraft\models\sam3, where Teststrip does not look, so it writes into LightCraft's folder and Teststrip finds no model. It also says 'Restart LightCraft'. docs/ai-masks.md tells people to run it
- The agent_folders tool of teststrip-cli mcp still answers Documents/ArtCraft/Agents/Teststrip, and its text names Documents/ArtCraft/Agents. The path comes from the shared framework crate craft-control (crates/mcp/src/live.rs, crates/mcp/src/backend.rs)
- Opening a library from a newer LightCraft (format v31) says it 'was written by a newer version of Teststrip' and advises updating Teststrip. For formats below 1001 it should name LightCraft (crates/catalog/src/journal.rs, function newer, and the Newer error in crates/catalog/src/lib.rs). The library is refused and left unchanged, so no data is at risk
- Owner's decision: if LIGHTCRAFT_LIBRARY is set for a real LightCraft, Teststrip opens and upgrades that library without asking (crates/engine/src/library.rs, library_override), against the spec's 'opening it is the person's choice'. LIGHTCRAFT_CONFIG_DIR was asked for by the spec; LIGHTCRAFT_LIBRARY was the author's addition
- Upgrading a LightCraft library here stops LightCraft from opening it. The notice says so and a backup of the old catalog file is kept
- Doubt: CI may be red. xtask ci runs clippy with --all-targets -D warnings, and the author's log (brand-clippy.log, before the final commit) shows 20 drop_non_drop errors in five ui-egui test files that this branch did not change. I ran clippy only without test code, which passes
- Merge conflicts, tested with git merge-tree: with wip/store in crates/catalog/src/journal.rs and crates/engine/src/library.rs; with wip/ingest in crates/ui-egui/src/app.rs and crates/ui-egui/src/app/frame.rs. Clean with the main line, wip/query, wip/reads and upstream/main
- Flatpak from source will probably fail offline: packaging/linux/flatpak/cargo-sources.json lists craft-libs 2be967e while Cargo.lock pins ef61dfcc (already stale upstream). The manifest installs NOTICE but not LICENSE-MIT and LICENSE-APACHE
- User guide links to releases/latest in docs/user/troubleshooting/preview-only-raw.md and raw-photos-look-dull.md, but install.md says there is no download yet. The Help link points at docs/user/index.md on main, so it works only after this is merged
- Docs still titled LightCraft: ROADMAP.md, docs/architecture.md, docs/web.md, docs/gpu-pipeline.md and others. SECURITY.md:54 gives the command 'lightcraft --control PORT', but the program is now teststrip
- Comments still name deleted workflows: packaging/.shellcheckrc, packaging/freebsd/package.sh, packaging/linux/flatpak/*.yml. No workflow runs packaging/check-app-specific.sh
- Unused code remains: the Nightly channel (apps/lightcraft/src/build_channel.rs, build_flavor.rs, profile_root.rs, crate craft-nightly) and the ArtCraft Launcher agent switch, which is fixed off (crates/ui-egui/src/agents.rs). Locales still hold unused ArtCraft and Discord strings
- Owner's decision: the 'Edit in PhotoCraft' integration with upstream's editor is still in Settings > External Editing and the Photo menu
- Owner's decision: the app id org.teststrip.Teststrip implies the domain teststrip.org, whose ownership is unverified (matters for Flathub and signing). The version is still upstream's 0.24.0
- The macOS copyright line in Info.plist.in names only the LightCraft authors, while Windows names both
- The welcome tour's 'Cull a shoot' text was replaced by an already translated sentence and no longer says that it finds bursts

## What to do next

1. Start from paused/brand (same files as 545ce5219) and merge the main line claude/lucid-cray-w0bqot into it; the merge was clean when tested at 33de51829
2. Fix tools/install-sam3.ps1: default folder %APPDATA%\Teststrip\models\sam3 and the app's name in its three texts, matching install-sam3.sh
3. Fix the newer-library message: in crates/catalog/src/journal.rs and lib.rs, name LightCraft when the format is below 1001; add a test with a v31 header
4. Give the MCP agent folder its own parent, for example Documents/Teststrip/Agents, by passing the folder from crates/mcp/src/live.rs instead of using craft-control's default, and reword the tool text
5. Ask the owner to decide: whether LIGHTCRAFT_LIBRARY should still be honoured, whether 'Edit in PhotoCraft' stays, whether the app id org.teststrip.Teststrip is right, and what version number to use
6. Run cargo xtask ci --quick --base 9565d0b78 for the full gate, including the complete ui-egui and engine suites. If clippy fails on drop_non_drop in the five ui-egui test files, fix those lines in a separate change, since they come from upstream
7. Run a Windows check with cargo check --target x86_64-pc-windows-gnu for the app and CLI, since cfg(windows) code changed
8. Have the branch reviewed, above all crates/engine/src/config.rs, library.rs, cmd/cull.rs and the text replacement in crates/ui-egui/src/i18n.rs
9. Merge brand into the main line before wip/store and wip/ingest, then resolve the conflicts there: crates/catalog/src/journal.rs, crates/engine/src/library.rs, crates/ui-egui/src/app.rs and crates/ui-egui/src/app/frame.rs
10. Clean the docs and comments: ROADMAP.md, docs/architecture.md, docs/web.md, SECURITY.md lines 41 and 54, the releases/latest links, comments naming deleted workflows, and a mention of crates/product in docs/design.md section 9
11. Take the after screenshots again with teststrip-cli snapshot --demo (main window, About, Settings, What's New) and save them with the before pictures
12. Before a first release: regenerate packaging/linux/flatpak/cargo-sources.json, install both licence files in the Flatpak, fix the macOS copyright line, build each package on its platform, and open a library written by a real LightCraft
13. Later, as its own change: remove the unused Nightly channel and ArtCraft Launcher code

## Checks

- passed: `cq check --workspace --all-targets --locked`: Passed at 545ce5219, exit 0, 4 min 56 s. Only notice: craft-fonts not embedded, so Chinese and Japanese text shows as boxes
- passed: `cargo xtask layers`: Passed: 36 crates, no layering violations
- passed: `cargo xtask assets`: Passed: 34 asset files, all attributed
- passed: `cargo xtask roots`: Passed: 37 crate roots carry the required attributes
- passed: `cargo xtask parity`: Passed: every command, control and path in docs/parity-checklist.md exists
- passed: `cargo xtask wasm`: Passed, exit 0, 7 min 7 s; 12 warnings in lightcraft-ui-egui
- passed: `cq clippy --locked --keep-going on product, fetch, raw, catalog, engine, mcp, gpu, ui-egui, cli, app and xtask, -- -D warnings (without --all-targets)`: Passed, exit 0. Test code was not linted
- passed: `cq fmt --all --check`: Passed
- passed: `lightcraft-ui-egui unit tests, filtered to names, links, languages, libraries, welcome, title bar, menus, culling dialog, About, notices and agents`: 331 passed, 0 failed, 4,278 not selected. Includes the welcome-tour translation test that failed for the author and the new other-library test
- passed: `lightcraft-ui-egui integration tests (tests/it)`: 84 passed
- passed: `lightcraft-engine unit tests, filtered to config, product, library, culling, import, map, persist, probe, sidecar, open_path and export`: 1,010 passed, 2 ignored, 3,064 not selected
- passed: `lightcraft-engine integration tests (tests/it)`: 6 passed, 3 ignored
- passed: `teststrip desktop app tests (package lightcraft)`: 180 passed
- passed: `teststrip-cli unit and integration tests (package lightcraft-cli)`: 17 and 46 passed
- passed: `lightcraft-mcp unit and integration tests`: 112 passed with 1 ignored, and 8 passed
- passed: `lightcraft-catalog unit tests, filter format_version`: 75 passed, 513 not selected
- passed: `cq test --lib for product, fetch, raw, meta and denoise-core`: All passed, 1 ignored. lightcraft-raw is 129 of 129, including the frozen DNG bytes test that failed for the author
- passed: `cq test -p xtask`: 115 passed with 1 ignored, and 9 passed
- passed: `cq test -p lightcraft-gpu --test shutdown`: 1 passed
- passed: `bash packaging/check-app-specific.sh`: Passed: package identity ok, macOS bundle types ok
- passed: `python3 -I packaging/linux/flatpak/test_generate_cargo_sources.py`: Passed, 18 tests
- passed: `bash -n on packaging/*.sh and packaging/*/*.sh`: Passed
- passed: `teststrip-cli opens a library with a LightCraft v30 header`: Passed: opened, upgraded to 1001, rating and pick kept, backup kept. Header rewritten by me on a library this build made
- **NOT PASSED**: `teststrip-cli opens a library with a v31 header`: Refused and left unchanged as it should be, but the message names the wrong program
- **NOT PASSED**: `teststrip-cli mcp --demo, agent_folders tool`: Server name is Teststrip, but the folder is still Documents/ArtCraft/Agents/Teststrip
- passed: `strace of teststrip-cli snapshot --demo in a home that also has LightCraft folders`: Passed: only ~/.config/teststrip was read, nothing of LightCraft's was touched
- **NOT PASSED**: `Full lightcraft-ui-egui and lightcraft-engine unit suites at the final commit`: NOT RUN by me beyond the filtered sets above
- **NOT PASSED**: `clippy --all-targets -D warnings, as xtask ci runs it`: NOT RUN by me. The author's earlier log shows 20 errors in ui-egui test files this branch did not change
- **NOT PASSED**: `Windows cross check, macOS build, MSI, DMG, Flatpak and Linux package builds`: NOT RUN

## API

```
lightcraft_product (crates/product, re-exported as lightcraft_engine::product): consts NAME, UPSTREAM, UPSTREAM_LIBRARY, ID, PROGRAM, CLI, FOLDER_WINDOWS, FOLDER_MACOS, FOLDER_UNIX, WEBSITE, HELP, ISSUES, CREDIT: &str; macros name!(), program!(), cli!(), id!(), website!() for use in concat!; fn wrote(&str) -> bool; fn names_it(&str) -> bool; fn named(&str) -> Cow<str>.
lightcraft_engine::product::other_library() -> Option<PathBuf>.
lightcraft_engine::library::{DEFAULT_NAME, default_dir(), library_override() -> Option<PathBuf>}.
lightcraft_engine::config::{config_dir(), cache_dir(), PORTABLE_MARKERS, PORTABLE_DATA_DIR}.
lightcraft_ui_egui::panels::notices::offer_other_library(&mut LightcraftApp, &Path).
Command photo.analyze {ids?, rejectBelow? (off), pickBest? (false), stackGroups?, burstGap?, similarity?, resetBursts?}.
Programs: teststrip [--library DIR | --memory] [--no-demo] [--control PORT] [files...]; teststrip-cli snapshot | render | run | commands | mcp.
Environment: TESTSTRIP_CONFIG_DIR, TESTSTRIP_LIBRARY (LIGHTCRAFT_CONFIG_DIR and LIGHTCRAFT_LIBRARY are read second); other LIGHTCRAFT_* variables keep their names.
```

## Files

- crates/product/src/lib.rs: every name, id, folder and link of the product
- crates/engine/src/product.rs: re-export, and the search for a LightCraft library
- crates/engine/src/config.rs: settings, cache and portable folders
- crates/engine/src/library.rs: default library folder and its overrides
- crates/engine/src/cmd/cull.rs: photo.analyze and its flag rules
- crates/ui-egui/src/i18n.rs: replaces the upstream name when a text is looked up
- crates/ui-egui/src/links.rs: help and GitHub links
- crates/ui-egui/src/panels/notices.rs: notice that offers LightCraft's library
- crates/ui-egui/src/dialogs.rs: About, welcome tour
- crates/ui-egui/src/dialogs/settings/agents.rs: AI Agents settings page
- apps/lightcraft/src/launch.rs, session.rs, main.rs: start options, help text, first start
- crates/catalog/src/journal.rs and crates/catalog/src/lib.rs: library format versions and the newer-library message to fix
- crates/mcp/src/live.rs and backend.rs: MCP server identity and the agent folder to fix
- tools/install-sam3.ps1: Windows model installer, still upstream's
- crates/raw/src/dngwrite.rs and crates/engine/src/files/probe.rs: software tag, and recognising files LightCraft wrote
- assets/app-icon/ and assets/ATTRIBUTION.md: icon and its provenance
- packaging/ and packaging/check-app-specific.sh: package identities and their check
- NOTICE, LICENSE-MIT, LICENSE-APACHE: licences and upstream credit
- docs/releasing.md, docs/user/: rewritten guides
- docs/design.md sections 1, 2 and 9: product rules this part follows
- $WORK/wf/wave1.js lines 124-150: the specification of this part (scratch folder, not in the repository)
