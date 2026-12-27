# Teststrip: the contact sheet that remembers

**Design direction • 27 December 2026**
Design direction informed by independent AI critiques, Apple’s design principles, the current source, and captured screens. Not an external design endorsement or a claim of award eligibility. Visual concepts are exploratory only; no runtime claim until independently tested.

## The verdict

Teststrip needs a coherent product redesign, not another pass at rounded corners. The reviewers independently found the same root cause: the inherited non-destructive image developer and the newer lifetime-archive culler compete to organize the entire window. The result is a six-mode tab bar, redundant icon navigation, editing controls when browsing, two permanent culling rails, multiple progress readouts and technical archive dialogs. Even a sparse state can feel crowded.

This is especially frustrating because Teststrip's underlying design contracts are good: one visual exposure for matching RAW/JPEG files, human-only decisions, durable cull runs, abstaining evidence, exact-file scope, reversible gestures and archive safety. The interface should make those strengths obvious rather than hide them behind controls.

## The signature

**A photograph is an exposure, not a file. A lifetime is a collection to revisit, not an inbox to empty.** Build a modern photographic light table with an editorial sense of place and the precision of a darkroom instrument. A user opens a contact sheet, expands one group into a beautiful full-size photograph, compares just the details that matter, decides with one clear gesture, and returns to the same spot in the collection. If they close Teststrip and return in a month, their place is still there. The archive view tells them where every original is and exactly what the next action will do.

### The architectural decision

Choose a **shared collection plus distinct working contexts**, not a skin over the current view tabs and not a separate app for each job. Library, Review, Develop are the main workspaces. Archive is always a visible status entry and opens a real workspace, rather than competing with camera-view buttons or being buried as a modal. Grid, Loupe, Compare and Board are ways of looking within the current context. Dates, folders, collections, People, Places and searches are sources. Keep the same navigation/selection model throughout; a review may freeze its exact membership rather than silently follow filter changes.

We considered keeping the existing tabs and applying better tokens (fast but structurally inadequate), and a single flat Library with transient overlays for everything (beautiful until complex editing, sustained review or recovery). Neither solves the core interaction problem. This proposal preserves the proven engine instead of rewriting the app natively from scratch. Native platform integration will be evaluated on actual Mac and Linux behavior, not simulated chrome.

## Screen-by-screen design

| Surface | Proposed experience |
|---|---|
| Library | A spacious paper-toned editorial contact sheet in light appearance; neutral dark alternative. Large, restrained collection names and date headings, real photo aspect ratios, small readable metadata, one collapsible source sidebar, optional Info. Collapsed groups and RAW+JPEG cards are unmistakable; expand without losing place. A time ribbon lets the photographer scrub years, zoom to months/days and navigate to an anchored sheet. A compact resume card returns directly to unfinished review. |
| First launch / Import | “Where are your photos?” Add existing folders without moving originals, copy from a memory card, or open an existing catalog. Show what is being cataloged, excluded or copied, physical vs exposure counts, destination and conflict policy. No local model assumption or required network. Import ends in a concise receipt and Review new photos / Show Library. |
| Review | The contact sheet opens into a near-edge-to-edge neutral photo stage, with a single horizontal sibling filmstrip and one decision dock. On-demand technical evidence and file details consume no permanent rail. Preserve capture order, inferred group explanation, preview quality and frozen hidden/protected scope. Button states come from the actual engine plan: `Keep & reject 3`, not ambiguous Keep that silently rejects others. One prior Pick/one hidden count remains visible if applicable; no files deleted by marking. `Leave & resume later` saves your place. |
| Compare / Board | Linked equal-scale comparison, explicit active/candidate identities, optional corresponding focus crops and original/preview quality. No score reorders your work. The compact contact-sheet Board displays actual rows and exact proposed actions; no giant blank panels. Escape returns to prior frame/anchor. |
| Find | Search with editable exact query chips, saved filters, count and reasons; show pending/unknown rather than fake zero. Semantic search is a separately qualified optional local capability, not an invented promise. People and Places are sources with photo counts, optional locally authorized analysis and offline behavior. |
| Develop | Explicit transition into the existing non-destructive developer, with common Light/Color controls first, advanced groups disclosed, scopes only when useful. Named versions, history and Before/After retain exact selection. A tightly edited workspace for precise work, not a permanently displayed editor in Library. |
| Export | Choose a task preset and exact scope, format, output location, naming/collision rule, metadata/GPS choices; warn about preview-only or unsupported outputs. Real result receipt, failure retry and reveal output. |
| Archive | A distinct quiet trust workspace: catalog vs physical original counts, last inventory, offline locations vs missing on mounted drives, backups and operation history. Catalog restore point is not originals backup. A repair plan uses actual old/candidate preview evidence only if present, shows file-vs-version scope and explicit untouched records. Never guess identity or promise safety. Every operation has a receipt and Undo only where truly supported. |
| Settings / Help | Searchable, grouped Appearance/accessibility, Library/metadata, Review/keys, Local Models, Performance/storage and Export. Native menus and command search expose complete capabilities, without duplicated toolbars. Context-sensitive shortcuts documented; no hidden essential gestures. |

## Visual direction

Use an **editorial light-table** design language with **scoped interactions and archive repair**. Pick a warm, softly grained paper-neutral chrome (no tint on the calibrated photo canvas), charcoal mat for review, a quiet deep green/teal action accent. Large serif display type for collection titles and dates only; legible neutral sans for all controls and numeric state, to feel both like a photography book and professional tool. Use licensed cross-platform fonts and system conventions, focus outlines, high-contrast labels and spacing rather than overusing cards, gradients or fake glass.

Review, not “Select,” is the preferred task label, to distinguish browsing selection from irreversible scope decisions; Develop, not “Studio,” is familiar to photographers. Archive is clearer than “Vault.” The Library/Review concepts already use this labeling; the Compare/Archive concepts retain the second reviewer's initial Vault label. All concept counts are illustrative; final navigation and visual tokens will be harmonized. Default inspectors are closed; compact contextual controls appear only when appropriate. For the timeline, scrub date granularity without altering decisions; current interval, visible scope and offline availability remain clear. Always keep alternatives to pointer-only interactions.

### What makes this interesting beyond visual polish

1. **Continuous time**: zoom years → months → days, keep the focus photo anchored, and return to exactly the same place. It feels like looking through a lifetime, not traversing a filesystem.
2. **Contact sheet becomes loupe**: deliberate, interruptible transition from group thumbnail to full photo, with sibling strip showing real group and count. Reduced-motion alternative is instantaneous. No change to flags on navigation.
3. **A decision you can trust**: exact dynamic action scope, readiness, machine abstention, and one meaningful Undo. Your artistic taste always wins; the machine contributes only evidence.
4. **Stewardship is a first-class workflow**: human-readable locations, exact repair/restore consequences and receipts. A person can understand what is backed up and what is not.

## Sequence: build the experience, not just the render

1. **Measure and unify the shell**: current UI actual captures and interaction baseline. Establish shared design tokens, one route model, source/selection history, contextual panels, native menus. Keep existing commands compatible. No editor tool rail on Library. Tests for selection, resize, focus, modes and accessibility.
2. **Redesign Library + Review as one loop**: date ribbon and grouped cards, exact return/resume, first-run and import receipt, larger stage, one filmstrip, exact engine-derived action dock, linked Compare, compact Board. Do not change existing grouping/Rank/decision algorithms for aesthetics.
3. **Make archive trust visible**: Archive workspace, reviewed plans/receipts, missing/offline/unassessed distinction, capabilities honest; visual preview only when actual supported. Test relink/restore, partial failures and exact physical scope.
4. **Finish the remaining surfaces**: People/Places/Search, Develop and Export, settings, command discovery, help, dark/light, localization, enlarged fonts and accessibility. No capability fabricated to fill a mockup.
5. **Native polish and qualify**: Apple Silicon and Linux x86-64 only; test actual app and platform menus, trackpad/keyboard, animation, text scaling, assistive technology, and display scaling. Existing Rust engine and egui UI remain the starting point; if native integration prevents the target, isolate the platform adapter rather than split the product.

## The common 90-second design test

Both reviewers applied their direction to the same proposed story. The fixture is six exposures, seven physical files: one RAW/JPEG pair with RAW Reject + JPEG Pick, a visible open candidate, three other eligible undecided exposures, one hidden. Begin on the selected grouped thumbnail in a named source. Expand into the frozen group, show the pair as Pick / Mixed and the exact member marks, choose the separate candidate, act only after the true engine plan and observed decision-quality frame are ready. A button can say “Keep & reject 3” only if the plan is in fact that candidate plus those three eligible siblings. Exact mixed marks and hidden frame stay unchanged. Undo restores marks and cursor, and a late group-update notification does not silently regroup. Back returns to the same filter, sort, scroll anchor and selection; close/reopen and Resume restores the compatible sitting. If incompatible, offer a new run explicitly. Follow the same story using keyboard only, compact 1025×700 with optional panels collapsed, and Reduce Motion with immediate orientation transitions. This storyboard establishes the shared product design test; the 90 seconds and behavior are not a measured demonstration of the new design.

## The release bar

No arbitrary award promise and no “looks done” screenshots. The proposed design needs real comparison versus current app, especially at 1440×900, 1100×700, 1025×700, different aspect ratios, light/dark, large text and screen readers. One source/selection truth, complete keyboard path, no mystery icon-only critical actions, no inaccessible scope or truncated counts, no surprise writes. Aim for a ≥15% median increase in actual displayed photo area where not already aspect-saturated, and ≥30% improvement in median time to a confirmed keeper in appropriate independent human tests. Targets, not measured results. Require zero unintended marks/physical operations across the seeded regression matrix; no weakening existing safety tests. Actual frame timings and interactive proof, not UI screenshots alone. Native VoiceOver/real Mac GUI testing is still required; Linux headless accessibility proof isn't equivalent.

Apple's [Design Awards](https://developer.apple.com/design/awards/) recognize interaction, innovation, visual design, inclusivity and other qualities. Our target is their standard of care across the whole experience, including [macOS platform conventions](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos) and [design principles](https://developer.apple.com/design/human-interface-guidelines/design-principles/). This is an aspirational design rubric. Independent human usability testing and an implemented product are needed before judging how close we get.

See the [first-shell visual contract](2026-12-27-quiet-shell-visual-contract.md) and [implementation plan](../plans/2026-12-27-quiet-shell.md) for the bounded first slice. The full timeline, durable anchor, new Review worktable and Archive workspace are later milestones.
