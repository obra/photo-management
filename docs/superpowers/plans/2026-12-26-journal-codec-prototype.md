# Journal Codec Prototype Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox syntax for tracking.

**Goal:** Measure a bounded Rust journal codec without changing product readers, writers, or catalog versions.

**Architecture:** An isolated diagnostic Cargo package takes the exact existing serialized body as an opaque byte string. CRC32 stays over the stored body. An explicitly opted-in, already-v1005 diagnostic writer can wrap a beneficial body in `{"codec":"zlib3-v1","n":N,"data":"…"}`; other callers retain old plain records. A reader wrapper returns distinct outcomes for unknown newer and CRC-valid invalid protected bodies; no dangerous tail repair logic.

**Tech Stack:** Rust, existing catalog flate2/zlib-rs and crc32fast dependencies, base64 and serde_json, standalone offline Cargo target.

**Spec:** This plan plus `docs/archive-scale-safety.md`, measured synthetic Python codec probe. No application format bump, no app flag, no production reader modifications; real Rust catalog replay and durability remain a later gate.

## Global constraints

- Existing record prefix, seq, CRC and newline exactly retained. Compression only after explicitly opted-in stored snapshot version 1005. Old capability refuses 1005 header. Do not infer header upgrade from a request to compress.
- Compress when body size >=512 and <=1 MiB, only if complete envelope shorter than body. Large plain operations remain valid.
- Bound envelope bytes and decompressed output; no concatenated/trailing payload, truncated stream or wrong length. CRC-valid malformed envelopes must return protected-damage, NOT torn tail. Unknown codec/op Newer, including at final record. No destructive recovery caller.
- A semantic-validation callback represents actual Rust op/shared/protected decoding in future integration; benchmark fixture checks only known miniature variants, not real catalog semantics.
- 200k synthetic fixture repetitions bounded by actual scratch/log cap (stream when estimating, no huge retention), compare throughput and record bytes independent of physical I/O.

## Tasks

1. Write contract tests for body/seq, opt-in/version, threshold/fallback, exact cap, bad CRC vs protected failure, unknown codec/op, truncated stream, trailing/concatenated stream, invalid base64/length, and mixed seq. Run against the old framing-only baseline, expect known red; implement bounded codec and rerun focused isolated tests offline.
2. Build standalone bounded bench feeding actual synthetic AddPhoto body capture plus rating and develop edits; preserve supplied JSON, include CRC/envelope and sequence, compare encode/decode CPU, bytes, process peak RSS; no product data writes. Report exact findings and limitations. Actual Rust catalog validation remains future work.
3. Source-review the branch; only commit isolated tools and documentation. No push or product version change.
