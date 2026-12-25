# Brief for everyone building Teststrip

> **Picking this up now?** "Where you work", "Building" and "Finishing" describe one small shared machine that is gone: ignore them, and build and push as
> [`STATUS.md`](https://github.com/obra/photo-management/blob/main/STATUS.md) says. "House rules for the code" still holds.

You are one of several engineers building **Teststrip**, a photo manager in Rust for archives of a million raws and JPEGs, many in
bursts. It is a fork of LightCraft. Owner: Jesse, a photographer and programmer. The owner asked for "industry leading", "deep and astonishingly
good". Build things the owner will use tomorrow, finished, not sketches.

Read first, in this order (they are short on purpose; the notes save you hours of code reading):
1. `docs/design.md` in your worktree: the product rules, the words, the contracts. **It wins over anything below or in the notes.**
2. The notes your task names, in `research/` (file:line maps of the existing code, traps, recipes).
Use `grep`/`Read` for the rest; do not re-survey the codebase.

## Where you work
- Your own git worktree, named in your task. Work only there. Never touch `obra/photo-management` itself or another worktree.
- Commit early and often on your worktree's branch (it is already checked out). Clear one-line subject, a body only when the why is
  not obvious.
- Do not push, fetch, rebase, open PRs, or use GitHub. Do not commit anything under `target/` or `.claude/`.
- Stay inside the files your task owns. If you must touch another file, make the smallest edit and list it in your report.

## Building (4 cores, 15 GB, shared by several of you)
- Always use `tools/cq` in place of `cargo` (it queues heavy builds): `cq test -p lightcraft-cull`,
  `cq clippy -p lightcraft-engine --all-targets -- -D warnings`, `cq fmt -p lightcraft-engine`. Your `target/` is pre-seeded from the same
  commit with the **test** profile, so use `cq test ...` (not `cq build`) for everything in debug; `--release` only when measuring.
- Never run the whole workspace, `cargo xtask ci`, or `cargo clean`. Never use `--workspace`.
- **Memory is the tight resource** (14 GB for everybody together; the interface crate alone takes 5 GB to compile). Never run `cargo`,
  `rustc` or `clippy-driver` directly, not even for a scratch crate or a `--release` measurement: only through `cq`, which lets the big
  crates compile one at a time and waits until there is memory. A simulation or benchmark of your own runs at `nice -n 10`, on one or two
  threads, for about a minute. If a compile dies with signal 9, that is memory: wait and run the same `cq` command again.
- Engine and ui-egui take minutes to compile. Batch your edits; `cq check -p <crate> --tests` first; run test filters
  (`cq test -p lightcraft-engine --lib -- cull_run::`), then the crate's whole suite once at the end.
- Commands that may take over 9 minutes: run in the background writing to a log in `$WORK/logs/`, then wait
  for the log to say it ended. Do not poll faster than every 20 s.
- Disk is limited: no second target folder, no big fixtures; temporary files in `$WORK/tmp/<your-name>/`.

## House rules for the code
- `#![forbid(unsafe_code)]`; no `unwrap/expect/panic/todo/unreachable` outside tests; functions under cognitive complexity 30 and 7 arguments;
  no wildcard imports; rustfmt as configured. Do not silence lints; fix the code.
- Layers: nothing below L5 may use egui; L1 crates use only L0 (and allowed neighbours). Everything below the apps must compile for wasm32: put
  threads, files and `Instant` behind `#[cfg(not(target_arch = "wasm32"))]` as neighbours do (`web_time` for time).
- Everything a panel does goes through a registered command. Interface text goes through `i18n::tr` / `tr_format!` (English only). Colours and
  sizes come from theme tokens. Plain words, sentence case, no jargon (see design.md section 2).
- Comments say why, briefly. Match the surrounding style. No dead code, no commented-out code, no "TODO".
- Tests check behaviour that could plausibly break; assert relations, not magic numbers; one integration binary per crate. A bug fix comes with a test
  that fails without it. Never delete, weaken or `#[ignore]` a test to get green. If an upstream test asserts behaviour we are changing on purpose,
  change the test and say so in your report.
- Clean room: never read or copy source from GPL/LGPL/AGPL programs (digiKam, RawTherapee, darktable, exiftool...). No other company's product or
  feature names in interface text. New dependencies only if already in Cargo.lock and MIT/Apache/BSD/Zlib/ISC; ask in your report otherwise.
- Never put a model name, a personal e-mail address or a private path into code, comments, commits or fixtures.

## Finishing
Before you report: `cq fmt` your crates, clippy clean with `-D warnings` on them, tests pass, everything committed, `git status` clean.
Your final message is read by the lead, not the user. Report, in under 500 words: what works now (with the command or test that shows it), numbers
measured (before/after), decisions you made that others must know (names, signatures, file formats), anything unfinished or uncertain, stated plainly.
Never report a check you did not run.
