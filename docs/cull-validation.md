# Cull: validation and remaining acceptance gates

The engine's catalog is the only owner of flags, ratings and color labels. The run
retains a frozen stop membership, navigation, observed/skip state, pace and taste.
A new renderer-driven run requires an exact Decision/Full presentation stamp;
a stand-in, stale stamp, old library or discarded UI pass cannot acknowledge it.

## Evidence

* Original isolated Wave 2 engine run: nine targeted tests passed on macOS
  (frozen membership, stale command refusal, scoped commit, review board,
  undo, backlog, restack and library reopen). This predates the integrated
  observed-only UI and is not a test of the current branch.
* Integrated pure cull/reads: 97 cull tests and 49 reads tests passed on the
  cloud stage containing the empty-run recovery correction. The later
  exact Left-undecided review category needs its own test run.
* The complete integrated engine/UI has not yet been validated here.
  Formatting is not compilation, and synthetic proof truth is not human
  keeper ground truth.

## Persistence and safety

A native run checkpoint is written atomically on a debounced worker.
Its optional required catalog journal sequence guards against a cursor
written ahead of a log lost in a crash. A shorter recovered journal rewinds
the frozen run to open photos, retains explicitly persisted skips and
observed state, clears uncertain taste, and takes flags only from the
recovered catalog. A matching sequence preserves a legitimate persisted
skip and cursor. The loader uses capped, no-follow regular-file reads so
a linked file, FIFO or malformed optional run record cannot block library
open. Closing/switching saves catalog decisions before attempting the
optional run-place flush. A failed or timed-out live writer still refuses
the switch rather than racing a second owner of the same files.

New regression tests (awaiting native engine execution): hostile linked/FIFO
metadata, simulated ahead-of-catalog checkpoint, genuine no-flag skip after
reopen, unsavable optional run directory with catalog flag recovery, observed
stamp guard, and explicit hidden-source/refused stale gesture.

## Outstanding gates

- The Wave 2 plan requires an ordered, retryable background XMP mirror with an
  activity row and flush on quit. The **isolated safety pilot** remains
  synchronous: automatic XMP is off by default, and enabling it can block a
  key on a slow/offline drive. The pilot records a versioned mirror intent in
  the same catalog transaction as each eligible metadata record, makes the
  catalog durable before writing XMP, and retains failed requests for reopen.
  Receipts acknowledge only the exact generation; ordinary undo queues a new
  generation instead of rewinding the outbox. A historical catalog restore
  retires historical requests without reusing their generations. These
  catalog-only regressions passed locally; integrated engine tests and the
  5 ms key budget with auto-write on remain unverified. Do not describe this
  pilot as asynchronous. Any background replacement must prove ordering and
  fencing against rename, move, quarantine/put-back, undo, retry, explicit
  saves, and close, including a blocked worker and a process crash.
- The run writer sends updates through an unbounded channel. A blocked disk
  can retain a backlog; the 500 ms debounce is not a guarantee of a
  one-second recoverable cursor on a hung or full disk. Fault matrix and
  bounded coalescing remain work. Final-path symlinks/FIFOs are refused;
  adversarial concurrent replacement of the run's parent directory has
  not been proven race-free.
- Restack membership and position are separately atomic files, not one
  multi-file transaction; a crash between writes can leave new partition
  with old position. Resume is keyed by photo identity, not a guessed
  index, and it never modifies catalog flags. Test every publication
  boundary before claiming exact crash behavior.
- Gesture undo and redo are the normal catalog undo entries with run cursor
  before/after. Same-session undo from other lenses is required. The plan
  does not require persisting the upstream general undo stack across process
  restart; only decisions and cursor must survive quit/crash. Taste's
  pending recent lessons can be undone; already learned older lessons
  cannot be removed exactly by late undo.
- The proof-shoot UI harness is opt-in and copies all input JPEGs into a
  disposable library. Set `TESTSTRIP_PROOF_SHOOT` to the folder containing
  `truth.csv` and `DCIM/100TEST`, and optional `LC_SHOTS_DIR` for private
  PNG captures. Run the ui-egui ignored test
  `proof_shoot_keyboard_walk_and_screenshots`. It asserts grouping, real
  keyboard decisions and one-step undo, and prints recommendation coverage
  and matches against the synthetic truth. No observed stamp is fabricated.
  It must actually run and the images be inspected before visual approval.
