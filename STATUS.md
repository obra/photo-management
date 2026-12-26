# Teststrip: status and handover

*26 December 2026. Experimental alpha integration; not a release.*

Teststrip is a local photo manager for a lifetime of pictures, built on LightCraft's Rust catalog and developer. Its focus is fast, human-controlled culling, a responsive large archive and explicit, recoverable file operations.

## Where it stands

All six foundation pull requests [#1](https://github.com/obra/photo-management/pull/1)–[#6](https://github.com/obra/photo-management/pull/6) are merged with their upstream ancestry preserved. The full foundation main [CI run](https://github.com/obra/photo-management/actions/runs/51882762254) passed lint and all four test shards.

The subsequent alpha candidate adds the resumable cull engine, survey and preview handling, virtualized Grid and Cull workspaces, review board/calendar, archive inventory, bounded verification, catalog backup and the limited managed-original quarantine and XMP pilots. The photo-first UI has real thumbnail-bearing stops, meaningful measurement and abstention states, keyboard and pointer decision guards, and explicit undo and reopen semantics. It never picks or rejects a frame automatically.

**Private beta foundation gate:** the [combined exact build](https://github.com/obra/photo-management/actions/runs/51941359972) passed all-target native source checks and strict catalog/engine/CLI/UI Clippy (validation `3cd11a22`, product `d81d60ff3`). Dot cloud ran **74/74** linked archive, safety, and UI gate checks; **82/82** scripted photo-first UX assertions with 33 actual screenshots; and **64/64** offline catalog backup/restore/relink/sidecar checks. The selected regression groups passed 18/19 follow-up, 12/12 shard 1 and 19/19 shard 4 checks. The single remaining failure was the wipe fixture: a successful Demo decode could supply a Quick preview despite its render offload reporting failure. A genuinely missing authored photo on the exact combined CLI rendered correctly in horizontal and vertical wipes, retaining its error and text on the proper side. The [narrow final build](https://github.com/obra/photo-management/actions/runs/51954241301) (validation `8ba65259`, product `caa88911b`) passed exact source/lint and linked the more rigorous missing-source test, which passed on Dot cloud both individually and within the **15/15** full linked before/after group. These groups overlap; they are not a distinct-test total. The only product change between the two candidates is that test fixture. Full normal main CI is the subsequent integration gate, not implied by these focused tests. Validation-only workflows are not merged into the product.

The v1004 catalog records positive managed-Copy publication provenance, bound to the qualified path/root/parent/file metadata, rather than inferring eligibility from ordinary recorded file facts. The 2002-record segmented test persisted the proof across compact/reopen, rejected a stale closed-session plan without moving either file, and successfully prepared a fresh same-session review. Legacy v1 prepared plans are refused; intact v1 receipts remain recoverable. The explicit grouped relink engine/CLI pilot supports reviewing and selecting exact missing-path references without assuming content identity; the grouped UI was subsequently validated; the unlimited-scale worker is not yet qualified. The later portability checks exercised isolated offline relink, independent copy paths, undo/redo, reopened catalog decisions and XMP field semantics, not third-party migration completeness.

**Public alpha trial and correction:** The [first public autobuild](https://github.com/obra/photo-management/actions/runs/51966962903) succeeded for Apple Silicon macOS and Linux x86-64. The subsequent [exact cull-feedback build](https://github.com/obra/photo-management/actions/runs/51997995610) (product `ca2df7c00`, validation `7c0c6b22`) passed all-target source checks, strict Clippy and native linked compilation. The exact Linux binaries passed **192/192** selected linked tests across 20 groups (zero selected failures/ignored/skips), including the independent query oracles, Cull restart, physical archive eligibility, Compare/Survey targeting, deletion confirmations, mixed-exposure badge, selection, keyword and grouped picker. An actual shipped-alpha catalog upgrade passed **125/125** assertions (17 old-fixture setup checks separately): matching RAW/JPEG always appear as one exposure, independent original file marks survive, stale split runs explicitly offer a fresh grouped run, virtual picks/rejects and selection reflect conservative exposure decisions, and clicking an original inspects that file. A real stage refresh passed **28/28**, preserving frozen membership, marks and place when late measurements identify stacks. The optional local YuNet detector passed **32/32** real headless checks on a public-domain portrait, including the missing-detector-to-analyzed transition without reopening or scanning, a readable rail at two viewport sizes, and zoom without changing decisions. No personal archives or photographs were used; these are overlapping focused tests and scripted scenarios, not a measure of keeper accuracy or production archive readiness. The previous full main CI was 4/5, with one tiny-height keyword fixture failure; its isolated corrected regression and all 12 picker tests passed, and the grouped relink UI passed 66 scripted assertions. The next normal main CI and two-target public autobuild remain separate gates. Validation-only workflows are not part of the product.

## Measured evidence and limits

| Scope | Evidence |
|---|---|
| Pure integrated product before final presentation work | 905 tests passed, 3 ignored catalog benchmarks, zero failures; four crates passed strict Clippy. |
| Native Linux pre-UX artifact | 18/18 cleanup/XMP priority checks, 7/7 engine regressions, 39/39 cull opening, 11/11 archive, 17/17 XMP mirror, 7/7 confined MCP; 22/22 desktop startup under isolated normal settings and actual version/help. The old-library group passed 11 with one explicitly ignored benchmark. |
| Actual redesigned headless UI | 82/82 scripted behavior and layout checks, 27/27 linked UI cases; 33 screenshots from the real renderer. Measured stage width 932/1440, 708/1100 and 633/1025. No native OS window or screen-reader certification. |
| Synthetic 1M catalog | 824 ms standalone reopen, ~69 bytes/photo catalog, warm date query 1.78 ms. Pair-heavy dataset exactly 300k companions, 700k exposures; held-snapshot 300-file write 1.24 ms. Not a native 1M UI, real photo or competitor speed measurement. |
| Decision-ready observation | 20-frame controlled JPEG walk median 20.35 ms, p95 64 ms; three cold-preview samples 585/350/332 ms. Not whole-app startup, arbitrary RAW performance or a population-level cold p95. |

Quarantine execution is a Linux-only, same-filesystem managed Originals pilot: at most 128 selected distinct paths and 4096 other resolvable catalog paths. Only qualifying managed Copy imports with v1004 path-bound publication proof and matching descriptor-derived file facts are eligible (legacy records are not retroactively stamped). Unknown/legacy/Add/Move or changed facts, physical aliases, companions and unresolved references refuse execution. Preparation is separate from explicit confirmation; it moves to an exclusive recovery shelf without permanent deletion or a reclaimed-bytes promise. Restore uses a receipt, not generic catalog undo. XMP mirroring is default-off and synchronous with a durable pending-write ledger. A catalog backup does not back up original photographs or sidecars.

No personal archives were accessed during validation. Native graphical interaction, macOS/Windows package and filesystem qualification, actual large multi-drive archives, complete archive restoration, real-world keeper accuracy, face-model coverage and full Lightroom/legacy migration semantics remain unproven. Do not infer production-readiness from the experimental alpha or fixture tests.

## Try it safely

Start with a disposable library, not an existing archive you rely on:

```sh
git clone https://github.com/obra/photo-management
cd photo-management
cargo run --release -p lightcraft -- --memory
# Separate empty persistent library:
cargo run --release -p lightcraft -- --no-demo --library /path/to/new-teststrip-library
# Actual headless rendering:
cargo run --release -p lightcraft-cli -- snapshot --demo -o app.png
```

Rust and platform dependencies are in [AGENTS.md](AGENTS.md) and the build/package tooling. Use the pinned workspace dependencies. Teststrip uses its own settings namespace; do not set inherited LIGHTCRAFT_CONFIG_DIR or point the alpha at a LightCraft library. Opening a legacy supported catalog may upgrade it; an earlier catalog backup is not a backup of your originals.

## What comes next

1. Qualify archive scale, volume/root identity, offline recovery and explicit durable receipts before lifting the pilot bounds.
2. Qualify grouped Missing Photos recovery at scale and an at-scale exact-path index. Extend the passed isolated portability drill to actual legacy/Lightroom migration semantics, unsupported/conflicting fields and complete archive restore.
3. Evaluate technical culling accuracy on rights-cleared real scenes with optional opt-in human keeper labels; distinguish ties and uncertainty from errors.
4. Build and evaluate local hybrid discovery and professional metadata workflows on top of reliable exact search, not before the archive is trustworthy.

Read [design.md](docs/design.md) for product contracts, the [world-class roadmap](docs/world-class-roadmap.md) for priorities and measured vs proposed gates, the [archive scale and safety plan](docs/archive-scale-safety.md), the [portability drill](docs/archive-portability-drill.md), and the [real-photo evaluation plan](docs/real-photo-evaluation.md). The [UX design](docs/superpowers/specs/2026-12-25-culling-ux-design.md) and [visual acceptance](docs/superpowers/specs/2026-12-25-culling-visual-qa.md) describe the private alpha candidate's intended behavior and actual validation procedure. The archived `paused/notes` ref remains historical research, not current status.
