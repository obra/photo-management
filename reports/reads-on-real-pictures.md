# Seen while running the reads crate on real pictures (24 Dec, snapshot of wt/reads at 21:36)
Inputs: progress-page/raw/*.json (+ .rgb), program progress-page/judge. Right frame chosen in both bursts, tie called on the untouched stack. To fix:
1. eagle frame 1 (DSC_0412): gaussian defocus (sigma ~5.5 px at 2048) is reported as CameraShake, focus "cause not clear", motion Poor. Defocus must never read as shake: say soft.
2. portrait frame 1 (DSC_0419): very soft face gets EyesClosed (tentative). A face this soft should give the gap "too soft to read the eyes", not "may be closed".
3. bracket: the frames differ in exposure bias on purpose; "Too close to call" between two of three reads oddly. Consider saying it is a bracket and not comparing at all.
