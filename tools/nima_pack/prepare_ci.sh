#!/usr/bin/env bash
# Explicit CI-only pinned acquisition and conversion. No repository credentials,
# user media, or cryptographic hashing. No model is uploaded by this script.
set -euo pipefail
if [[ $# != 2 ]]; then echo 'usage: prepare_ci.sh fresh-stage linux-x86_64|macos-arm64' >&2; exit 2; fi
stage=$1
platform=$2
case "$platform:$(uname -s):$(uname -m)" in
    linux-x86_64:Linux:x86_64|macos-arm64:Darwin:arm64) ;;
    *) echo 'Native CI architecture mismatch' >&2; exit 2 ;;
esac
if [[ "$stage" != /* || -e "$stage" || -L "$stage" ]]; then
    echo 'A fresh absolute CI stage is required' >&2; exit 2
fi
: "${GITHUB_SHA:?exact project CI revision required}"
: "${GITHUB_RUN_ID:?exact numeric workflow run required}"
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
mkdir -m 700 "$stage"
mkdir -m 700 "$stage/input" "$stage/data" "$stage/reports" "$stage/isolated-home"
python -m venv "$stage/venv"
"$stage/venv/bin/python" -m pip install --disable-pip-version-check --only-binary=:all: --no-deps -r "$root/tools/nima_pack/requirements.txt"
"$stage/venv/bin/python" -m pip check
# Exact, immutable official source only. No mirrors, redirects, git checkout
# of arbitrary upstream executable code, archives, or AVA content.
base='https://raw.githubusercontent.com/idealo/image-quality-assessment/dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31'
fetch() {
    local url=$1 dest=$2 cap=$3 status
    status=$(curl --proto '=https' --tlsv1.2 --fail --silent --show-error \
        --connect-timeout 20 --max-time 120 --max-filesize "$cap" --retry 2 \
        --output "$dest" --write-out '%{http_code}' "$url")
    test "$status" = 200
}
fetch "$base/models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5" "$stage/input/model.hdf5" 13174216
fetch "$base/LICENSE" "$stage/data/LICENSE-APACHE-NIMA" 32768
# Structural licence checks only; preserve the exact fetched legal text.
grep -q 'Apache License' "$stage/data/LICENSE-APACHE-NIMA"
grep -q 'Version 2.0' "$stage/data/LICENSE-APACHE-NIMA"
grep -q 'idealo internet GmbH' "$stage/data/LICENSE-APACHE-NIMA"
cp "$root/tools/nima_pack/NOTICE" "$stage/data/NIMA-NOTICE.txt"

# Conversion/parity consumes the already-acquired pinned data; fail closed if
# the hosted runner cannot isolate network. Do not pass GitHub tokens/settings.
python_in_isolation() {
    local envcmd=(env -i "PATH=$stage/venv/bin:/usr/bin:/bin" "HOME=$stage/isolated-home"
        "TMPDIR=$stage/isolated-home" OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 HDF5_PLUGIN_PRELOAD=::)
    if [[ "$platform" == linux-x86_64 ]]; then
        sudo -n unshare --net -- setpriv --reuid "$(id -u)" --regid "$(id -g)" --clear-groups \
            "${envcmd[@]}" "$stage/venv/bin/python" "$@"
    else
        # macOS hosted runner only. Explicitly deny network; no privilege change.
        /usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)' \
            "${envcmd[@]}" "$stage/venv/bin/python" "$@"
    fi
}
python_in_isolation "$root/tools/nima_pack/convert_nima.py" --source "$stage/input/model.hdf5" --output "$stage/data/model.onnx"
python_in_isolation "$root/tools/nima_pack/qualify.py" \
    --source "$stage/input/model.hdf5" --model "$stage/data/model.onnx" \
    --report "$stage/reports/python.json" --provenance "$stage/data/NIMA-PROVENANCE.json" \
    --build-revision "$GITHUB_SHA" --workflow-run "$GITHUB_RUN_ID" --platform "$platform"
# No artifact upload here. The qualification workflow publishes proof JSON only.
