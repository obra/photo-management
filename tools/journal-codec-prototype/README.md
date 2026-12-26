# Experimental journal-only codec (not integrated)

A standalone diagnostic package. This is **not** a Teststrip library reader, writer or version upgrade. No app code, CLI capability, catalog format constant or configuration default is modified. The package has its own Cargo workspace and lockfile; normal Teststrip workspace builds do not include it.

The codec takes the existing selected serialized operation body (which may already be shared/protected/plain), retains the normal sequence/CRC32 framing and optionally wraps it using zlib level 3 and base64. Only a diagnostic caller explicitly supplying durable snapshot version 1005 and opt-in can use the compressed representation. The application is still v1004. Real header persistence/upgrades must be implemented and tested before integrating this codec. The codec's decode result distinguishes known malformed protected content from torn or damaged framing; the future reader must preserve this distinction through recovery/resync/lookahead, not truncate a CRC-valid invalid final record. The 1 MiB compression/decompression cap is experimental; old larger operations remain plain. Canonical envelope bytes are bounded before parsing; ordinary/plain JSON parsing still has existing-size characteristics. The semantic callback uses generic JSON; real catalog serde Op/shared/protected decoding is not included.

## Run
From this directory, with a Rust compiler and cached pinned dependencies:
```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo run --release --locked -- <synthetic-body-jsonl> plain 200000
cargo run --release --locked -- <synthetic-body-jsonl> adaptive 200000
```
Input is one synthetic operation body per line (AddPhoto, SetRating or SetDevelop shapes only), max 6000 records/64 MiB. The bounded bench cycles the input up to 200,000 logical records, in batches of 250; it never materializes the entire encoded stream or uses a photo library. Timings exclude body serialization (input is already serialized), real catalog mutation, real I/O and recovery. For independent source fixtures, use retained synthetic proof from the existing archive-scale probe; do not use private data. Use process RSS from OS accounting separately.

## Dot measurements, Dec 26, 2026

Contract tests red on framing-only baseline (3 explicit behavior failures), then green 7/7, with no skips. Strict standalone Clippy passed. Release binary was built offline using cached project-version flate2/zlib-rs, crc32fast, base64 and serde. The input was the earlier 5,400-body synthetic probe (1,200 captured synthetic AddPhoto, 2,400 varied schema-shaped AddPhoto, 1,200 ratings, 600 develop edits), repeated as bodies (not 200k distinct scenes or valid full catalog replay).

|200k record, batch250|Plain|Adaptive zlib3|
|---|---:|---:|
|Encoded logical bytes|701,851,522|311,481,142|
|Compressed records|0|155,555|
|Encode seconds|.267 / .319|6.170 / 6.041|
|Decode JSON + sequence seconds|4.794 / 5.024|7.139 / 7.196|
|Elapsed seconds|5.085 / 5.373|13.328 / 13.250|
|Fresh process peak RSS KiB|25,680 / 25,608|24,968 / 25,232|

Full framed size savings 55.62%. These four alternating CPU runs are not native journal disk timings; plain encode has no serialization cost, whereas compressed encode includes zlib and base64. CPU cost substantially increases; adaptive decode also parses envelope. The earlier Python fdatasync probe provided separate I/O behavior and actual v1004 CLI refusal proof. For actual adoption measure Rust real serialization/shared encoding, app mutation, writes and replay on a rights-free fixture with enough disk, partial append/recovery, old-executable upgrade refusal, snapshot backup/restore and wasm. Current Rust experiment shows a storage tradeoff, not a latency or durability win. Do not lift any archive bounds based on this diagnostic.

## Bounded follow-up sweep (same Dot, same body stream)

Added diagnostic modes `level1` (>=512B, retain only smaller full envelope), `level1-large` (>=4096B and >=40% full record savings), `level3-large` (same gates), `level1-ratio` (>=512B and >=50% savings after encoding). Existing `adaptive` remains zlib3 >=512B and any real savings. These modes are isolated; no application versions or settings changed. Both prototype codec tags use the same bounded zlib decoder, and the new exact fixture test verifies old reader refusal and threshold behavior. 8/8 contracts and strict Clippy passed. LZ4 and zstd are absent from the product lock and the available local cached archives; no additional dependencies fetched.

Fresh run of the same 200,000 body-record stream, body serialization excluded, batch250 no I/O. Two repeats for plain/level1-large (median of 2); one for each other mode. Logical decimal MB, seconds, process peak KiB:

|Mode|Encoded MB|Saved|Compressed count|Encode s|Decode s|Elapsed s|RSS KiB|
|---|---:|---:|---:|---:|---:|---:|---:|
|Plain|701.85|0%|0|.253|5.200|5.468|25,612|
|Level1-large|540.66|22.97%|14,800|.760|5.379|6.153|25,506|
|Level3-large|526.00|25.06%|14,800|1.114|5.441|6.571|25,400|
|Level1-ratio|540.66|22.97%|14,800|3.697|5.608|9.336|25,692|
|Level1|415.99|40.73%|155,555|3.630|7.308|10.959|25,228|
|Level3 adaptive|311.48|55.62%|155,555|6.115|7.417|13.546|25,232|

Plain repeats elapsed 5.724/5.212s; level1-large 6.083/6.224s. Other runs single, no claims about small decode differences. The Pareto frontier for bytes/CPU elapsed includes plain, level1-large, level3-large, level1, level3 adaptive. The ratio-only level1 mode yields identical bytes to level1-large but wastes CPU trying compression on every eligible small body. Only large history-shaped synthetic AddPhoto bodies exceed 4096B here; real shared-settings journal serialization may make them substantially smaller, so size selectivity in the actual product is unknown.

### Simplified break-even throughput

Bytes saved divided by incremental encode or decode seconds gives the estimated **write-only** or **read-only** sequential disk MB/s at which a codec would offset extra CPU time. Combined is 2×saved bytes / elapsed delta, assuming one write plus one read at same effective throughput. Below these throughputs a simple serial I/O+CPU model favors compression, above it plain is theoretically faster. This is not a measured filesystem break-even, excludes fsync, cache, parallelism and real application operations.

|Mode|Write-only MB/s|Read-only MB/s|Combined MB/s|
|---|---:|---:|---:|
|Level1-large|318|900|470|
|Level3-large|204|731|319|
|Level1-ratio|47|396|83|
|Level1|85|136|104|
|Level3 adaptive|67|176|97|

Decode deltas for selective modes are particularly noisy; don't overinterpret their read-only estimates. In the measured CPU-only setting selective L1 incurs small incremental time per logical record while saving ~23% of stream bytes, but full adaptive has a substantially larger encode cost. Park all modes as diagnostic; if integrating later, test selective large-body L1 first on genuinely shared-encoded operation streams and application durability, not broad default compression.
