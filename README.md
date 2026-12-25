# Teststrip: working notes

What was learned, planned and found while building Teststrip, up to the pause on 25 December 2026. Not part of the product, and not meant to be merged.
**Start with [`STATUS.md` on `main`](https://github.com/obra/photo-management/blob/main/STATUS.md)**; it says what to read here and when.

| Folder | What is in it |
|---|---|
| `plan/` | The task for every part, in three waves: `wave1.md` foundations, `wave2.md` engine, `wave3.md` interface. Each has what to build, what to measure and what a reviewer should attack. `BRIEF.md` is the house rules every builder was given. `scripts/` holds the originals, for Claude Code's workflow tool |
| `reports/` | `<part>-stopped.md`: an audit of each unfinished branch, with its open defects and next steps. **Read the one for the part you pick up.** `<part>-built.md` and `-reviewed.md`: what the authors and reviewers said, with the APIs. Where they disagree, believe the later one: stopped, then reviewed, then built |
| `research/` | Maps of LightCraft's code with file and line, the older Teststrip's algorithms and decisions, what other tools do, and `mockup-e.png`, the culling layout the owner approved |
| `measurements/` | The unchanged LightCraft at a million photos, and its test results: what "before" means |
| `progress-page/` | Source of the page that shows the work so far. Its pictures and data are not here |
| `tools/` | Scripts that kept several builds going on one small machine (4 cores, 14 GB). You do not need them on a normal computer |

Reading hints

- File and line numbers in `research/` are for LightCraft at commit `a85e76c7e`, the import this fork starts from. `git show a85e76c7e:path` shows the file they mean.
- "Uncommitted" and "worktree" in the audits: that work is now the last commit, titled "Paused: ...", on the branch `paused/<part>`.
- `$WORK` was a scratch folder on a machine that no longer exists. Whatever mattered from it is here. `cq` was a wrapper for `cargo`; read it as `cargo`.
- `docs/design.md` in the repository wins over anything here.
- `research/landscape.md` was written from search results, not from the pages themselves; it says how far to trust each claim.
