# Real-photo culling qualification after alpha

**What we know now:** docs/reads-validation.md reports 49 native read tests, 0/120 false-clear synthetic unrelated verdicts, four actual Google HDR+ captures/19 native frames all tied, 11/12 wins with imposed Gaussian blur (four scene sources), and 5 closed/10 open face-cue occurrences from one real blink video using supplied landmarks. Those are technical safety screens, not estimates of human keeper accuracy. Current 134-JPEG proof is synthetic perturbation of six CC0 sources. Real paired DNG+JPEG proof used one camera's embedded JPEG with copied EXIF, not a separate camera JPEG.

## Rights-checked sources and their exact proper use

- [Google HDR+ dataset](https://www.hdrplusdata.org/dataset.html), Hasinoff et al., CC BY-SA. 3,640 camera bursts, 28,461 DNGs; six Nexus/Pixel bodies, 2–10 exposures each. Curated 153 bursts/37 GiB, full 765 GiB. Anonymous selectively downloadable input folders. Retain input DNGs + small source metadata; no full archive. Select non-person scenes for private research, respecting authors' scientific intent and privacy warning. Reference-frame index is merge alignment anchor, not human best. Final JPG is merged, never same-exposure companion. Older capture may include long final exposure, useful veto and bracket stress.
- [RealBlur author release](https://github.com/rimchang/RealBlur), CC BY 4.0; [original project](https://graphics.postech.ac.kr/researches/RealBlur/) captures real aligned sharp/blur pairs from Sony A7R III, wide/tele and low light. Test split 980 pairs/50 scene groups. Authors released native RAW in 2026. Sample individual native pairs only if file layout allows bounded retrieval; otherwise use the smallest released JPEG paired slice. A two-camera aligned blur pair is technical ground truth, not the same camera's burst or photographer preference; check full vs stored source compatibility; never relabel motion as optical focus.
- [Cambridge HDR deghosting exposure stacks](https://doi.org/10.17863/CAM.6881), CC BY 4.0 except specifically noted items. Real RAW and JPEG sequences with both motion and motion-free reference, exposure-only zip 1.22 GB. Choose 8–12 independent scene groups after examining README and actual EXIF; some JPEGs may be derived/processed, so same-exposure companion claims need actual metadata provenance. The supplied subjective labels concern merged HDR images, not single-frame keepers. [SI-HDR](https://doi.org/10.17863/CAM.87333) is a second CC BY 4.0 repository with 181 raw exposure stacks; raw zip 19.99 GB, defer unless storage budget supports it. Use deliberate bracket no-winner and cross-frame motion, not mislabel intentional exposures as failed flash.
- [Johannes Sood's real focus sweep](https://huggingface.co/datasets/jjjsood/focus-stack-sample), CC BY 4.0. One Canon R5 II macro sequence, 999 CR3 originals. First ten native frames approximately 85MB; additionally select widely separated depth slices. Every frame can serve a focus merger at its own depth; correct output often FocusMoved/abstention, not a single "sharpest" winner. One capture, no independent scene count inflation. TIFFs are developed, not original companion JPEGs. [Helsinki Deblur Challenge](https://zenodo.org/records/4916176), [explicit CC BY 4.0 institutional metadata](https://datakatalogi.helsinki.fi/items/03c80abf-b2e8-41d3-be49-a3ae4809ae77/full), optical defocus paired sharp text across 20 levels, differing noise and mirrored camera geometry; technical calibration only. Select a small level/split archive or official examples, no broad download.
- [raw.pixls.us](https://raw.pixls.us/) uploader CC0 declaration and per-file license (some historical entries are not CC0); intentionally requests non-person, well-lit camera originals, not series. Use exact CC0 entries across Canon, Nikon, Sony, Fuji, Panasonic, Ricoh, Leica, Olympus/OM, Pentax, phone formats for metadata/decode/preview stress. Extract embedded camera JPEG and add minimal copied EXIF only when legitimate; tag as derived, not independent camera companion. Actual separate camera RAW+JPEG pair proof should come from a licensed source such as Cambridge *if* exact capture timestamps/camera/shape confirm both files, or new opt-in capture across different bodies.
- [Original CC BY-SA 3.0 blinking video](https://commons.wikimedia.org/wiki/File:20140529_-_Blinking.webm), Clément Bucco-Lechat, 5.8s, explicit personality-rights warning. Existing PI-free validation as documented (one subject, overlapping video frames, manually supplied landmarks), not product training, broad face benchmark, or consent inference. Most readily located face datasets are NC/research-only or annotation rights separate from image/personality rights: [RT-BENE](https://zenodo.org/records/3685316) CC BY-NC-SA, [ReLoBlur](https://leiali.github.io/ReLoBlur_homepage/) CC BY-NC-SA. Exclude from commercial/general product corpus. Favor opt-in adult subject and photographer written permission for this purpose; no identity inference, no user originals, no scraping.
- Human keeper methodology: [Princeton/Adobe Automatic Triage for a Photo Series](https://gfx.cs.princeton.edu/pubs/Chang_2016_ATF/) 5,953 photo series/15,545 personal images, 98,780 human pairwise judgments; collection for academic research, own benchmark download/license page unavailable in read-only search. [Microsoft burst photo selection](https://www.microsoft.com/en-us/research/publication/real-time-burst-photo-selection-using-a-light-head-adversarial-network/) reports 14,769 bursts/246,715 images, 64.1% human top-one and 86.2% top-three agreement; no permissive data release verified. Not product fixtures; use paper methodology as precedent, not their inaccessible pictures. Likewise a 94 native-focus-burst [academic dataset](https://github.com/araujoalexandre/FocusStackingDataset) has no explicit data license on author repository; do not ingest absent permission.

Every acquired item needs manifest: source URL, dataset/version, photographer/attribution, exact license, subject consent/limitations, capture family/scene/device, file count and purpose, no private location/serial/name exported. Keep originals in private disposable corpus, separate from repo; redistribution of transformed data only with compatible attribution/share-alike and consent; no downloads/contact today.

## Practical tiers

**Tier A — next bounded run, 20–40 genuine scene groups plus technical pairs, not a large download.** Start with existing held-out four HDR+ scenes (regression only, not fresh test) then 8–12 new non-person HDR+ bursts across phone bodies (sample input-only by folder; 2–5GB cap, stop when reached), 10–20 separate RealBlur scene-group pairs if individually accessible, 8–12 Cambridge bracket sets from 1.22GB exposure-only archive, 10–20 CR3 macro frames selected over different focus regions, 10 CC0 raw.pixls camera models for embedded decode/metadata, current synthetic and blink regression. Run in separate jobs respecting actual disk. Do not count pairs, macro slices or synthetic variants as independent new bursts. Read README/terms and file size before acquisition; archive rights exceptions checked. Freeze one index list before examining outcomes. No huge downloads or model downloads without separate scope.

**Tier B — 100 genuinely independent shutter bursts, prospective capture and labels.** 30 people/group/portrait (adult opt-in, glasses, hats, varied skin tones, pose, head turns and eye states), 25 action/shake/panning (moving subject + stabilized/static background), 20 focus-plane shifts/AF miss including deliberate shallow DOF, 15 normal/bracket/flash/low-light, 10 night lights/low texture/unrelated lookalikes. Sample 5–15 frames each; mix six+ camera families, RAW+JPEG where possible, manual and autofocus, edited/exported/look-alikes adversaries separated. Obtain permission for specific product evaluation, optional screenshot/publishing excluded by default. Include quality-relevant frames and real non-winners; no staged gallery curation. No asking anybody now; opt-in capture is a later approved task.

**Tier C — 300–500 independent true bursts with enough *called* clear cases to quantify harm.** Recruit only opt-in photographers/subjects under approved protocol; if sources unavailable, say exactly what is missing rather than substituting synthetic data. Keep intentional brackets/focus sweeps/hard negatives in their own panel. Reserve 25% of photographers and at least one camera family unseen for final held-out data; no split within one burst, adjacent capture, crop, person, session, or linked RAW/JPEG. Select calibration/development/test before reading. Treat repeated captures from same scene and participant as statistical clusters.

## Annotation and acceptance

Blind review random presentation order, never algorithm badges/filename/rating/source evidence. Photographer indicates acceptable keeper set, ties, intentional bracket/pan/focus intent; at least three independent technical reviewers mark subject region, relative sharpness, camera vs subject motion/unknown, blink/open/uncertain, framing/light, and multiple acceptable keeps. Record uncertainty and disagreement. Human preference separate from objective technical defect; a sharp candid eyes-closed frame can intentionally be a keeper. For human ranking use pairwise ties and a consensus set, not majority label coerced to one best. Track photographer preferences and per-reviewer distributions separately. No exported identities, biometric profiles or private photo library.

- False clear winner = algorithm names Clear outside adjudicated technically acceptable set **or** claims materially decisive where adjudicated indistinguishable; report wrong winner and overconfident tie separately, with coverage denominator. Conditional error among clear calls; unconditional false clear per eligible burst; acceptable-set recall on ties; fraction of useful calls; abstention reasons. Zero unavoidable hard false calls on deliberately different scenes, source mismatch, brackets or focus moved without a known subject. Never reward default abstention: publish risk–coverage curve, macro-strata results, exact counts/Wilson or exact binomial intervals by independent scene; cluster bootstrap by shoot/photographer. Zero errors over 100 independent clear calls only bounds error at ~3% one-sided 95%; ~150 zero-error calls bound ~2%, ~300 ~1%. Report denominators; do not claim 1% from 100 scenes.
- Compare existing full vs stored/early verdicts for same exact keys, calibration drift, false clear upgrades and downgraded/abstained cases. Independent synthetic mild/severe noise, crop, JPEG encoding, ISO, flash failure, missing source & mismatched metadata remain regressions, not real keeper evidence. Face cue: report recall/precision of tentative Poor only on reliably annotated eyes; abstention on tiny/blurry/turned/no-model; per-person split, separate detector recall from manually provided landmarks. No identity labels.
- Pair integrity: true positives match capture time (including timezone/subsec), camera body, filename stem and folder, shape/crop and format; test same filename across volumes, different body/time/shape, duplicate RAW, JPEG export, HEIF rotation/crop, edited copies, missing settings/timestamps, stale source/volume and permission. Report false folds separately (zero wrong fold is critical; conservative no-fold tolerated). Verify exact scoped flag/rating/label undo and prior hidden semantics, no original/sidecar changes except explicit authorized decisions. 
- UI actual stage polling: compare current baseline 20-frame headless median 20.35ms/p95 64ms/max70.4ms; 3 fresh-library cold Enter→observed 332–585ms. New ≥10 scene-cohort runs ×20 distinct stage transitions, >=3 repeats cold/warm, JPEG/native raw/available cached and offline volume paths, 1440×900,1100×700,1025×700 and light/dark. Measure monotonic request→first actual observed picture at decision quality, initial stand-in→decision and read arrival; no 3.5s settle artifact. Include decode duration, queue high-water, cache hit/size, bounded working set, timeouts, perf frame/layout and stable geometry. Headless does not establish native OS input/performance; later explicit native-window test on supported platforms using disposable copies. Report p50/p95/max and failures, not averages only. No automatic decisions, no claims from screenshot alone.

## Executed true focus-plane abstention seed (26 December 2026)

Using five unmodified, non-person Canon EOS R5 Mark II CR3 originals (indices 000,
250, 500, 750, 998; 44.77 MB) from Johannes Sood's
[focus-stack sample, CC BY 4.0](https://huggingface.co/datasets/jjjsood/focus-stack-sample),
the exact alpha native CLI imported all five. Their capture-time gaps naturally
placed them in five stops; for this explicit focus-sweep test they were manually
joined into one reviewed stack. The actual headless script completed 106 successful
commands. Its final full verdict was Unread / NoDetail, with two Different and three
NoDetail focus observations, all five exposures rated Good, no recommended frame
and every catalog flag unchanged. This is correct conservative abstention on the
one macro scene, not positive identification of FocusMoved, a benchmark of keeper
accuracy, five independent captures, or evidence about a photographer's intention.

## Executed automatic temporal grouping probe (27 December 2026)

The exact public Linux x86-64 CLI `eeeb524f524014f42f155e95de36eeffa1716119`
imported 19 original DNGs across four existing
[Google HDR+ capture groups](https://hdrplusdata.org/dataset.html), CC BY-SA
(Hasinoff et al., *Burst photography for high dynamic range and low-light
imaging on mobile cameras*, ACM TOG 35(6), 2016).
All four provider groups (5/4/5/5 records) matched automatic Cull stop membership
before explicit scanning and after all 19 reads and a no-op refresh. Pairwise
against provider membership: 36 true positives, 135 true negatives, no false
positives or negatives. Fourteen originals have valid capture dates (26 true
positives, 65 true negatives); five have a shared 1969 placeholder despite a
2014 provider group. The latter group supplies no within-stratum negatives.
The valid groups' timestamps agree to the subsecond internally and are far
apart between groups: an easy temporal regression, not a general error rate.

A second frozen selection from the full provider index used the two closest
adjacent same-device-prefix capture directories (1.428 seconds apart by provider
folder timestamps), all three original DNGs from each (47.77 MB total).
Independent EXIF and native import confirm the same camera make/model and a
1.421-second gap between groups. Same-scene, similar-viewpoint captures in
preserved provider directories grouped 3+3 before analysis, after six completed
reads and refresh, and in a fresh postscan run: 6 true-positive and 9 true-negative
pairs. With the exact same originals copied into one folder and renamed to a
continuous camera-like sequence (a **filename/folder-only control**, not actual
camera paths), Cull grouped all six together before and after analysis. Against
the strict provider shutter-group oracle this is 6 true positives, 9 false
positives, 0 false negatives (40% precision, 100% recall in this one control).
A supplemental flat-folder control retaining the reset file counters agreed.
All physical flags stayed unchanged; no timestamps were edited and no manual
joins or commits made. No dataset imagery is distributed.

The flat control is within the default two-second grouping gap. Provider folder
boundaries and original counter resets are relevant evidence, and a nearby
related capture can deliberately be grouped into a useful culling choice.
`Why::Burst` is an inferred temporal review stop, not a verified camera shutter
event. Neither a merge against the strict trigger oracle nor these small samples
establish a culling defect or human keeper accuracy. Make the reason and scope of
the current Keep action clear, preserve individual decisions and explicit split,
and keep independent near-capture/different-viewpoint tests separate from keeper
ranking and from RAW/JPEG same-exposure matching.
