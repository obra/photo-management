# Teststrip: status and handover

*26 December 2026. Private alpha integration; not a release.*

Teststrip is a local photo manager for a lifetime of pictures, built on LightCraft's Rust catalog and developer. Its focus is fast, human-controlled culling, a responsive large archive and explicit, recoverable file operations.

## Where it stands

All six foundation pull requests [#1](https://github.com/obra/photo-management/pull/1)–[#6](https://github.com/obra/photo-management/pull/6) are merged with their upstream ancestry preserved. The full foundation main [CI run](https://github.com/obra/photo-management/actions/runs/51882762254) passed lint and all four test shards.

The subsequent alpha candidate adds the resumable cull engine, survey and preview handling, virtualized Grid and Cull workspaces, review board/calendar, archive inventory, bounded verification, catalog backup and the limited managed-original quarantine and XMP pilots. The photo-first UI has real thumbnail-bearing stops, meaningful measurement and abstention states, keyboard and pointer decision guards, and explicit undo and reopen semantics. It never picks or rejects a frame automatically.

**Final exact archive/UI gate:** [source and relocatable build](https://github.com/obra/photo-management/actions/runs/51898824713) succeeded for validation head `008732539` (product `1ffe21aef`). Dot cloud ran 56/56 linked tests (4 Archive UI, 12 cleanup, 6 XMP, 7 engine regressions, 27 UX), zero failures or skips; the same artifact passed all 82 scripted UI assertions and rendered 33 screenshots. A fresh ordinary managed Copy successfully recorded its precise timestamp and prepared quarantine without moving either path; the linked UI test exercised disabled confirmation, explicit movement, receipt and put-back, while a replaced destination was refused. The temporary CI-only branch is not part of the product.

## Measured evidence and limits

| Scope | Evidence |
|---|---|
| Pure integrated product before final presentation work | 905 tests passed, 3 ignored catalog benchmarks, zero failures; four crates passed strict Clippy. |
| Native Linux pre-UX artifact | 18/18 cleanup/XMP priority checks, 7/7 engine regressions, 39/39 cull opening, 11/11 archive, 17/17 XMP mirror, 7/7 confined MCP; 22/22 desktop startup under isolated normal settings and actual version/help. The old-library group passed 11 with one explicitly ignored benchmark. |
| Actual redesigned headless UI | 82/82 scripted behavior and layout checks, 27/27 linked UI cases; 33 screenshots from the real renderer. Measured stage width 932/1440, 708/1100 and 633/1025. No native OS window or screen-reader certification. |
| Synthetic 1M catalog | 824 ms standalone reopen, ~69 bytes/photo catalog, warm date query 1.78 ms. Pair-heavy dataset exactly 300k companions, 700k exposures; held-snapshot 300-file write 1.24 ms. Not a native 1M UI, real photo or competitor speed measurement. |
| Decision-ready observation | 20-frame controlled JPEG walk median 20.35 ms, p95 64 ms; three cold-preview samples 585/350/332 ms. Not whole-app startup, arbitrary RAW performance or a population-level cold p95. |

Quarantine execution is a Linux-only, same-filesystem managed Originals pilot: at most 128 selected distinct paths and 4096 other resolvable catalog paths. Only qualifying managed Copy imports with recorded file size and modification time are eligible. Unknown/legacy/Add/Move or changed facts, physical aliases, companions and unresolved references refuse execution. Preparation is separate from explicit confirmation; it moves to an exclusive recovery shelf without permanent deletion or a reclaimed-bytes promise. Restore uses a receipt, not generic catalog undo. XMP mirroring is default-off and synchronous with a durable pending-write ledger. A catalog backup does not back up original photographs or sidecars.

No personal archives were accessed during validation. Native graphical interaction, macOS/Windows package and filesystem qualification, actual large multi-drive archives, complete archive restoration, real-world keeper accuracy, face-model coverage and full Lightroom/legacy migration semantics remain unproven. Do not infer production-readiness from the private alpha or fixture tests.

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
2. Prove a fresh isolated catalog export/restore/relink and real migration semantics field by field, including unsupported and conflicting fields.
3. Evaluate technical culling accuracy on rights-cleared real scenes with optional opt-in human keeper labels; distinguish ties and uncertainty from errors.
4. Build and evaluate local hybrid discovery and professional metadata workflows on top of reliable exact search, not before the archive is trustworthy.

Read [design.md](docs/design.md) for product contracts, the [world-class roadmap](docs/world-class-roadmap.md) for priorities and measured vs proposed gates, the [archive scale and safety plan](docs/archive-scale-safety.md), the [portability drill](docs/archive-portability-drill.md), and the [real-photo evaluation plan](docs/real-photo-evaluation.md). The [UX design](docs/superpowers/specs/2026-12-25-culling-ux-design.md) and [visual acceptance](docs/superpowers/specs/2026-12-25-culling-visual-qa.md) describe the private alpha candidate's intended behavior and actual validation procedure. The archived `paused/notes` ref remains historical research, not current status.
