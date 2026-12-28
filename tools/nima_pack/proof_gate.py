"""Review public CI run/report metadata, never model bytes or hashes."""
import argparse
import json
import math
from pathlib import Path
import re
import stat

REPO = "obra/photo-management"
WORKFLOW = ".github/workflows/aesthetic-model-qualification.yml"
ID = "idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1"
SOURCE = "dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31"
CASES = ["black_5x7", "white_5x7", "asymmetric_7x5", "pillow_tie_512x7"]
RAW_BYTES = 12_978_595
REPORT_FILES = {"reports/python.json", "reports/native.json", "data/NIMA-PROVENANCE.json"}
REPORT_DIRS = {"reports", "data"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_bounded_json(path):
    st = path.lstat()
    require(stat.S_ISREG(st.st_mode) and 0 < st.st_size <= 64 << 10, "Invalid report object/size")
    return json.loads(path.read_text(encoding="utf8"))


def inspect_run(data, jobs, source, run):
    require(re.fullmatch(r"[0-9a-f]{40}", source) is not None and run > 0, "invalid exact qualification identity")
    dispatch = data.get("event") == "workflow_dispatch" and data.get("head_branch") == "main"
    explicit_ref = (data.get("event") == "create" and data.get("head_branch") == f"dot/nima-qualify-{source}"
                    and (data.get("actor") or {}).get("login") == "obra"
                    and (data.get("triggering_actor") or {}).get("login") == "obra")
    # REST workflow run metadata can include the workflow ref after @.
    # Accept only the exact branch associated with the already-checked event.
    branch = data.get("head_branch")
    paths = {WORKFLOW, f"{WORKFLOW}@{branch}", f"{WORKFLOW}@refs/heads/{branch}"}
    require(data.get("id") == run and data.get("head_sha") == source
            and (dispatch or explicit_ref)
            and data.get("path") in paths and data.get("status") == "completed"
            and data.get("conclusion") == "success"
            and data.get("repository", {}).get("full_name") == REPO
            and data.get("head_repository", {}).get("full_name") == REPO,
            "qualification must be a successful exact-main repository run")
    attempt = data.get("run_attempt")
    require(type(attempt) is int and attempt > 0, "missing run attempt")
    selected = jobs.get("jobs", [])
    require(len(selected) == 2 and jobs.get("total_count") == 2, "expected exactly two native qualification jobs")
    for platform in ("linux-x86_64", "macos-arm64"):
        matched = [j for j in selected if platform in j.get("name", "")]
        require(len(matched) == 1 and matched[0].get("status") == "completed"
                and matched[0].get("conclusion") == "success", f"native proof missing/failed: {platform}")
    return attempt


def error(value, threshold):
    return type(value) in (int, float) and math.isfinite(value) and 0 <= value < threshold


def native_rows(data):
    require(data.get("model_id") == ID and data.get("model_bytes") == RAW_BYTES
            and data.get("preprocess_revision") == 1 and data.get("count") == 4, "wrong native model identity/size/count")
    rows = data.get("rows", [])
    require([r.get("name") for r in rows] == CASES, "wrong native fixtures")
    for row in rows:
        for key, limit in {"logit_max_error":2e-4, "distribution_max_error":2e-5,
                           "mean_error":2e-4, "dispersion_error":2e-4}.items():
            require(error(row.get(key), limit), f"native reference {row.get('name')} / {key}")


def check_provenance(p, source, run):
    require(p == {"modelId":ID, "sourceRepository":"https://github.com/idealo/image-quality-assessment",
                  "sourceRevision":SOURCE, "sourcePath":"models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5",
                  "converter":"teststrip-nima-keras216-canonical-v1",
                  "buildRevision":source, "workflowRun":run}, "invalid qualification provenance")


def check_reports(path, source, run, platform):
    seen_files, seen_dirs = set(), set()
    for f in path.rglob("*"):
        name = f.relative_to(path).as_posix()
        mode = f.lstat().st_mode
        if stat.S_ISREG(mode):
            seen_files.add(name)
        elif stat.S_ISDIR(mode):
            seen_dirs.add(name)
        else:
            raise ValueError("unexpected report object")
    require(seen_files == REPORT_FILES and seen_dirs == REPORT_DIRS, "unexpected report files")
    p = read_bounded_json(path / "reports/python.json")
    n = read_bounded_json(path / "reports/native.json")
    provenance = read_bounded_json(path / "data/NIMA-PROVENANCE.json")
    check_provenance(provenance, source, run)
    require(p.get("status") == "PASS" and p.get("platform") == platform
            and p.get("source") == source and p.get("workflowRun") == run
            and p.get("modelId") == ID and p.get("modelBytes") == RAW_BYTES and p.get("preprocessRevision") == 1
            and p.get("nodes") == 165 and p.get("initializers") == 138 and p.get("count") == 4,
            "wrong numerical qualification report")
    require(p.get("ops") == {"Conv":27,"BatchNormalization":27,"Relu":54,"Sub":54,"GlobalAveragePool":1,"Flatten":1,"Gemm":1},
            "wrong canonical op inventory")
    rows = p.get("rows", [])
    require([r.get("name") for r in rows] == CASES, "wrong numerical fixtures")
    thresholds = {}
    for lhs,rhs in (("ort","numpy"),("ort","frozen"),("numpy","frozen")):
        for key in ("logit","distribution","mean","dispersion"):
            thresholds[f"{lhs}_vs_{rhs}_{key}"] = 2e-5 if key == "distribution" else 2e-4
    for row in rows:
        for key, limit in thresholds.items():
            require(error(row.get(key), limit), f"Python reference {row.get('name')} / {key}")
    os_name, arch = {"linux-x86_64":("linux","x86_64"),"macos-arm64":("macos","aarch64")}[platform]
    require(n.get("status") == "PASS" and n.get("source") == source and n.get("workflowRun") == str(run)
            and n.get("os") == os_name and n.get("arch") == arch, "wrong native platform/source/run")
    native_rows(n.get("native", {}))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", required=True)
    p.add_argument("--run", type=int, required=True)
    p.add_argument("--run-json", type=Path, required=True)
    p.add_argument("--jobs-json", type=Path, required=True)
    p.add_argument("--linux", type=Path)
    p.add_argument("--macos", type=Path)
    a = p.parse_args()
    attempt = inspect_run(read_bounded_json(a.run_json), read_bounded_json(a.jobs_json), a.source, a.run)
    if a.linux is None and a.macos is None:
        print(f"attempt={attempt}")
    else:
        require(a.linux is not None and a.macos is not None, "both qualification report artifacts required")
        check_reports(a.linux, a.source, a.run, "linux-x86_64")
        check_reports(a.macos, a.source, a.run, "macos-arm64")
        print(f"PASS: exact-main authored numerical and native provenance on both targets; run {a.run} attempt {attempt}")


if __name__ == "__main__":
    main()
