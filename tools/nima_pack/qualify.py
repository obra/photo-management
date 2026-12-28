"""Numerical qualification of the pinned, freshly converted artifact.

No user images, external photo fixtures, network, byte-identity comparisons
or raw-model digests. Frozen authored expectations are independent of the
new graph. NumPy evaluates the original HDF5 weights without ONNX Runtime.
"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import stat

os.environ["OPENBLAS_NUM_THREADS"] = "1"
os.environ["OMP_NUM_THREADS"] = "1"
os.environ["HDF5_PLUGIN_PRELOAD"] = "::"
import numpy as np
import onnx
import onnxruntime as ort
from PIL import Image
from convert_nima import weights, COUT, STRIDE2, BN_EPS, EXPECTED_OPS

MODEL_BYTES = 12_978_595
SOURCE_REPO = "https://github.com/idealo/image-quality-assessment"
SOURCE_REV = "dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31"
SOURCE_PATH = "models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5"
MODEL_ID = "idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1"
CONVERTER = "teststrip-nima-keras216-canonical-v1"


def numpy_logits(w, rgb):
    # Independent NHWC convolution and depthwise calculation from the
    # training-format weights; no ORT, converter graph or native model code.
    def bn(y, layer):
        return np.clip((y-w[layer,"moving_mean"])/np.sqrt(w[layer,"moving_variance"]+BN_EPS)*w[layer,"gamma"]+w[layer,"beta"],0,6)
    a = np.pad(rgb, ((1,1),(1,1),(0,0)))
    y = np.zeros((112,112,32), dtype=np.float32)
    for u in range(3):
        for v in range(3):
            y += a[u:u+224:2,v:v+224:2] @ w["conv1","kernel"][u,v]
    y = bn(y, "conv1_bn")
    for i in range(1, len(COUT)+1):
        st = 2 if i in STRIDE2 else 1
        h, wd, c = y.shape
        a = np.pad(y, ((1,1),(1,1),(0,0)))
        z = np.zeros(((h+st-1)//st,(wd+st-1)//st,c), dtype=np.float32)
        layer = f"conv_dw_{i}"
        k = w[layer,"depthwise_kernel"]
        for u in range(3):
            for v in range(3):
                z += a[u:u+h:st,v:v+wd:st] * k[u,v,:,0]
        z = bn(z, layer+"_bn")
        layer = f"conv_pw_{i}"
        y = bn(z @ w[layer,"kernel"][0,0], layer+"_bn")
    if y.shape != (7,7,1024):
        raise ValueError("Unexpected independent convolution result")
    return y.mean(axis=(0,1)) @ w["dense_1","kernel"] + w["dense_1","bias"]


def authored():
    # Exactly the four synthetic recipes in the previous actual frozen proof.
    return [
        ("black_5x7", Image.new("RGB", (5,7))),
        ("white_5x7", Image.new("RGB", (5,7), (255,255,255))),
        ("asymmetric_7x5", Image.fromarray(np.fromfunction(lambda y,x,c:(29*y+47*x+61*c)%256,(5,7,3),dtype=int).astype(np.uint8))),
        ("pillow_tie_512x7", Image.fromarray(np.fromfunction(lambda y,x,c:(11*y+37*x+71*c)%256,(7,512,3),dtype=int).astype(np.uint8))),
    ]


def measure(logits):
    a = np.asarray(logits, dtype=np.float64)
    if a.shape != (10,) or not np.isfinite(a).all():
        raise ValueError("Invalid logits")
    p = np.exp(a - a.max())
    p /= p.sum()
    bins = np.arange(1, 11)
    mean = p @ bins
    dispersion = np.sqrt(p @ ((bins - mean)**2))
    if not (1 <= mean <= 10 and 0 <= dispersion <= 4.5):
        raise ValueError("Invalid aesthetic score")
    return p, mean, dispersion


def expect(a, b, frozen):
    p, mean, sd = measure(a)
    q, qm, qs = measure(b)
    frozen_logit = np.asarray(frozen["logits"])
    frozen_dist = np.asarray(frozen["distribution"])
    errors = {
        "ort_vs_numpy_logit": float(np.max(np.abs(a-b))),
        "ort_vs_numpy_distribution": float(np.max(np.abs(p-q))),
        "ort_vs_numpy_mean": float(abs(mean-qm)),
        "ort_vs_numpy_dispersion": float(abs(sd-qs)),
        "ort_vs_frozen_logit": float(np.max(np.abs(a-frozen_logit))),
        "numpy_vs_frozen_logit": float(np.max(np.abs(b-frozen_logit))),
        "ort_vs_frozen_distribution": float(np.max(np.abs(p-frozen_dist))),
        "numpy_vs_frozen_distribution": float(np.max(np.abs(q-frozen_dist))),
        "ort_vs_frozen_mean": float(abs(mean-frozen["mean"])),
        "numpy_vs_frozen_mean": float(abs(qm-frozen["mean"])),
        "ort_vs_frozen_dispersion": float(abs(sd-frozen["distribution_sd"])),
        "numpy_vs_frozen_dispersion": float(abs(qs-frozen["distribution_sd"])),
    }
    for name, error in errors.items():
        if not np.isfinite(error) or error >= (2e-5 if name.endswith("distribution") else 2e-4):
            raise ValueError(f"{frozen['name']} {name}: {error}")
    return errors


def graph(path):
    st = path.lstat()
    if not stat.S_ISREG(st.st_mode) or st.st_size != MODEL_BYTES:
        raise ValueError("Wrong canonical ONNX file length or object")
    model = onnx.load_model(path, load_external_data=False)
    g = model.graph
    if len(g.node) != 165 or len(g.initializer) != 138:
        raise ValueError("Wrong graph inventory")
    ops = dict(Counter(n.op_type for n in g.node))
    if (ops != EXPECTED_OPS or model.ir_version != 9
        or [(x.domain,x.version) for x in model.opset_import] != [("",13)]
        or any(n.domain for n in g.node)
        or any(t.external_data or t.data_location == onnx.TensorProto.EXTERNAL for t in g.initializer)):
        raise ValueError("Wrong graph signature")
    if len(g.input) != 1 or len(g.output) != 1:
        raise ValueError("Wrong input/output count")
    def shape(v):
        return [d.dim_value for d in v.type.tensor_type.shape.dim]
    if (g.input[0].name != "input" or g.output[0].name != "logits"
        or shape(g.input[0]) != [1,3,224,224] or shape(g.output[0]) != [1,10]
        or g.input[0].type.tensor_type.elem_type != onnx.TensorProto.FLOAT
        or g.output[0].type.tensor_type.elem_type != onnx.TensorProto.FLOAT):
        raise ValueError("Wrong input/output geometry")
    onnx.checker.check_model(model, full_check=True)
    return ops


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", required=True, type=Path)
    p.add_argument("--model", required=True, type=Path)
    p.add_argument("--report", required=True, type=Path)
    p.add_argument("--provenance", required=True, type=Path)
    p.add_argument("--build-revision", required=True)
    p.add_argument("--workflow-run", required=True, type=int)
    p.add_argument("--platform", required=True, choices=["linux-x86_64","macos-arm64"])
    a = p.parse_args()
    if len(a.build_revision) != 40 or any(c not in "0123456789abcdef" for c in a.build_revision) or a.workflow_run <= 0:
        raise ValueError("Expected exact immutable project CI source/run metadata")
    ops = graph(a.model)
    w = weights(a.source)
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = opts.inter_op_num_threads = 1
    session = ort.InferenceSession(str(a.model), opts, providers=["CPUExecutionProvider"])
    frozen = json.loads((Path(__file__).resolve().parents[2] / "crates/faces/src/aesthetic/authored_expected.json").read_text())
    cases = authored()
    if [n for n,_ in cases] != [r["name"] for r in frozen] or len(frozen) != 4:
        raise ValueError("Expected exactly four authored frozen cases")
    rows = []
    for (name, im), row in zip(cases, frozen):
        if list(im.size) != row["source_size"]:
            raise ValueError("Unexpected authored dimensions")
        rgb = np.asarray(im.resize((224,224), Image.Resampling.NEAREST), dtype=np.float32)/np.float32(127.5)-np.float32(1)
        native_input = np.ascontiguousarray(rgb.transpose(2,0,1)[None])
        a_logits = session.run(["logits"], {"input":native_input})[0][0]
        b_logits = numpy_logits(w, rgb)
        rows.append({"name":name, **expect(a_logits, b_logits, row)})
    provenance = {
        "modelId": MODEL_ID, "sourceRepository": SOURCE_REPO, "sourceRevision": SOURCE_REV,
        "sourcePath": SOURCE_PATH, "converter": CONVERTER,
        "buildRevision": a.build_revision, "workflowRun": a.workflow_run,
    }
    report = {
        "status": "PASS", "scope": "fresh pinned conversion and independent authored numerical qualification, not user approval",
        "platform": a.platform, "modelBytes": MODEL_BYTES, "nodes": 165, "initializers":138,
        "ops": ops, "modelId": MODEL_ID, "preprocessRevision": 1, "source": a.build_revision,
        "workflowRun": a.workflow_run, "versions":{"numpy":np.__version__, "onnx":onnx.__version__, "ort":ort.__version__},
        "count":len(rows), "tolerances":{"logitMeanDispersion":2e-4,"distribution":2e-5}, "rows":rows,
    }
    for path, data in ((a.report, report),(a.provenance, provenance)):
        with path.open("x", encoding="utf8") as fp:
            json.dump(data, fp, indent=2)
            fp.write("\n")
    print(json.dumps({"status":"PASS","count":len(rows),"platform":a.platform,"modelBytes":MODEL_BYTES}))


if __name__ == "__main__":
    main()
