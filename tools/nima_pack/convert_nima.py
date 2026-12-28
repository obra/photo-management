"""PROPOSAL: deterministic build-only canonical NIMA converter.
Not an application installer or generic checkpoint import. Input must already
be acquired from the reviewed idealo commit by the authorized build pipeline.
Never use on arbitrary external HDF5. No runtime photo access, network or hashes.
Locally conversion-tested; not qualified as a production model artifact.
"""
import argparse
import os
import stat
from pathlib import Path
from collections import Counter
os.environ.setdefault("OPENBLAS_NUM_THREADS","1")
os.environ.setdefault("OMP_NUM_THREADS","1")
# No dynamically loaded HDF5 filter plugins needed by the pinned simple datasets.
os.environ["HDF5_PLUGIN_PRELOAD"]="::"
import h5py
import numpy as np
import onnx
from onnx import helper as H, numpy_helper as N, TensorProto as T

STRIDE2={2,4,6,12}
COUT=[64,128,128,256,256,512,512,512,512,512,512,1024,1024]
BN_EPS=0.001

def weights(path):
    # Only exact public data file; bounded, known shapes and finite float32 values.
    statinfo=Path(path).lstat()
    if not stat.S_ISREG(statinfo.st_mode) or statinfo.st_size != 13_174_216:
        raise ValueError("Expected the regular pinned idealo checkpoint (13,174,216 bytes)")
    data={}
    with h5py.File(path,"r") as f:
        if f.attrs["keras_version"]!="2.1.6" or f.attrs["backend"]!="tensorflow":
            raise ValueError("Unexpected training format")
        def read(layer,name,shape):
            p=f"{layer}/{layer}/{name}:0"
            # No links outside the file or unknown filter plugins.
            obj=f
            for key in p.split("/"):
                if not isinstance(obj.get(key,getlink=True),h5py.HardLink): raise ValueError(p)
                obj=obj[key]
            if (not isinstance(obj,h5py.Dataset) or obj.shape!=shape or obj.dtype!=np.float32
                or obj.is_virtual or obj.id.get_create_plist().get_nfilters()!=0 or obj.external is not None):
                raise ValueError(f"unexpected tensor {p}")
            a=obj[()]
            if not np.isfinite(a).all(): raise ValueError(p)
            data[layer,name]=a
        def bn(layer,n):
            for q in ("gamma","beta","moving_mean","moving_variance"): read(layer,q,(n,))
            if np.any(data[layer,"moving_variance"] < 0): raise ValueError(layer)
        read("conv1","kernel",(3,3,3,32)); bn("conv1_bn",32)
        n=32
        for i,out in enumerate(COUT,1):
            read(f"conv_dw_{i}","depthwise_kernel",(3,3,n,1)); bn(f"conv_dw_{i}_bn",n)
            read(f"conv_pw_{i}","kernel",(1,1,n,out)); bn(f"conv_pw_{i}_bn",out)
            n=out
        read("dense_1","kernel",(1024,10)); read("dense_1","bias",(10,))
    return data

def make_original_onnx(w):
    nodes=[]; init=[]; x="input"
    def const(name,a):
        init.append(N.from_array(np.asarray(a, dtype=np.float32),name))
        return name
    def node(op,inputs,out,**kwargs):
        nodes.append(H.make_node(op,inputs,[out],name=out,**kwargs)); return out
    def block(layer,kind,stride,pad):
        nonlocal x
        if kind=="dw":
            k=w[layer,"depthwise_kernel"].transpose(2,3,0,1); groups=k.shape[0]
        else:
            k=w[layer,"kernel"].transpose(3,2,0,1); groups=1
        x=node("Conv",[x,const(layer+"_w",k)],layer+"_conv",kernel_shape=k.shape[2:],strides=[stride,stride],pads=[pad]*4,group=groups)
        bn=layer+"_bn"
        x=node("BatchNormalization",[x]+[const(bn+"_"+p,w[bn,p]) for p in ("gamma","beta","moving_mean","moving_variance")],bn,epsilon=BN_EPS)
        # Clip is exact ReLU6 for finite inference; Rust interpreter may implement
        # it directly or emit max and min, not change border semantics.
        x=node("Clip",[x,"lo","hi"],layer+"_relu")
    const("lo",np.float32(0)); const("hi",np.float32(6))
    block("conv1","conv",2,1)
    for i in range(1,14):
        block(f"conv_dw_{i}","dw",2 if i in STRIDE2 else 1,1)
        block(f"conv_pw_{i}","conv",1,0)
    x=node("GlobalAveragePool",[x],"pool")
    x=node("Flatten",[x],"flat",axis=1)
    node("Gemm",[x,const("dense_w",w["dense_1","kernel"]),const("dense_b",w["dense_1","bias"])],"logits")
    graph=H.make_graph(nodes,"idealo_nima_mobilenetv1_keras216", [H.make_tensor_value_info("input",T.FLOAT,[1,3,224,224])],[H.make_tensor_value_info("logits",T.FLOAT,[1,10])],initializer=init)
    model=H.make_model(graph,opset_imports=[H.make_opsetid("",13)],producer_name="teststrip-private-nima-proof",ir_version=9)
    onnx.checker.check_model(model, full_check=True)
    return model


EXPECTED_OPS={"Conv":27,"BatchNormalization":27,"Relu":54,"Sub":54,
              "GlobalAveragePool":1,"Flatten":1,"Gemm":1}

def canonicalize(model):
    """Replace only the exact finite-checkpoint ReLU6 clips by accepted native ops."""
    g=model.graph
    if len(g.node)!=84 or len(g.initializer)!=139:
        raise ValueError("Unexpected original graph inventory")
    if any(t.external_data for t in g.initializer):
        raise ValueError("External ONNX data")
    constants={t.name: float(N.to_array(t)) for t in g.initializer if t.name in ("lo","hi")}
    if constants!={"lo":0.0,"hi":6.0}: raise ValueError("Unexpected clip bounds")
    new=[]; clips=0
    for n in g.node:
        if n.op_type!="Clip":
            new.append(n)
            continue
        if list(n.input[1:])!=["lo","hi"] or len(n.output)!=1 or n.attribute:
            raise ValueError("Unexpected clip")
        x=n.input[0]; y=n.output[0]; clips+=1
        new.extend([
            H.make_node("Relu",[x],[y+"_positive"],name=y+"_positive"),
            H.make_node("Sub",[x,"six"],[y+"_minus6"],name=y+"_minus6"),
            H.make_node("Relu",[y+"_minus6"],[y+"_excess"],name=y+"_excess"),
            H.make_node("Sub",[y+"_positive",y+"_excess"],[y],name=y),
        ])
    if clips!=27: raise ValueError("Unexpected ReLU6 count")
    old=[t for t in g.initializer if t.name not in ("lo","hi")]
    old.append(N.from_array(np.array([6],dtype=np.float32),"six"))
    del g.node[:];g.node.extend(new);del g.initializer[:];g.initializer.extend(old)
    if len(g.node)!=165 or len(g.initializer)!=138 or dict(Counter(n.op_type for n in g.node))!=EXPECTED_OPS:
        raise ValueError("Unexpected canonical signature")
    onnx.checker.check_model(model,full_check=True)
    return model

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source",required=True,type=Path)
    p.add_argument("--output",required=True,type=Path,
                   help="Fresh staging file; no overwrite allowed")
    a=p.parse_args()
    if a.output.exists() or a.output.is_symlink():
        raise ValueError("Output already exists")
    # Preserve historical graph metadata, including producer string, while v1
    # is qualified. A metadata rename is a new artifact requiring qualification.
    model=canonicalize(make_original_onnx(weights(a.source)))
    serialized=model.SerializeToString(deterministic=True)
    if len(serialized)!=12_978_595:
        raise ValueError("unexpected canonical length; do not widen native allowlist")
    with a.output.open("xb") as f:
        f.write(serialized)
    print("canonical model:",len(serialized),"bytes; 165 nodes, 138 initializers")

if __name__=="__main__":
    main()
