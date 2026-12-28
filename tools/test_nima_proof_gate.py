"""Unit tests of metadata/proof contracts only. No model, network, photos."""
import json
from pathlib import Path
import tempfile
import unittest
from nima_pack import proof_gate as gate

HEAD = "a" * 40
RUN = 1234


def workflow_run():
    return {"id": RUN, "head_sha":HEAD,"head_branch":"main","event":"workflow_dispatch",
            "path":gate.WORKFLOW,"status":"completed","conclusion":"success",
            "repository":{"full_name":gate.REPO},"head_repository":{"full_name":gate.REPO},
            "run_attempt":1}


def jobs():
    return {"total_count":2,"jobs":[{"name":f"native-reference ({platform})","status":"completed","conclusion":"success"}
                                  for platform in ("linux-x86_64","macos-arm64")]}


def fixture_report(root, platform):
    root.mkdir()
    (root / "reports").mkdir()
    (root / "data").mkdir()
    errors = {f"{a}_vs_{b}_{k}": 0.000001 for a,b in (("ort","numpy"),("ort","frozen"),("numpy","frozen"))
              for k in ("logit","distribution","mean","dispersion")}
    python = {"status":"PASS","platform":platform,"source":HEAD,"workflowRun":RUN,
              "modelId":gate.ID,"preprocessRevision":1,"modelBytes":gate.RAW_BYTES,"nodes":165,"initializers":138,
              "ops":{"Conv":27,"BatchNormalization":27,"Relu":54,"Sub":54,"GlobalAveragePool":1,"Flatten":1,"Gemm":1},
              "count":4,"rows":[{"name":n,**errors} for n in gate.CASES]}
    os_name, arch = {"linux-x86_64":("linux","x86_64"),"macos-arm64":("macos","aarch64")}[platform]
    native={"status":"PASS","source":HEAD,"workflowRun":str(RUN),"os":os_name,"arch":arch,
            "native":{"model_id":gate.ID,"model_bytes":gate.RAW_BYTES,"preprocess_revision":1,"count":4,
                      "rows":[{"name":n,"logit_max_error":0.000001,"distribution_max_error":0.000001,
                               "mean_error":0.000001,"dispersion_error":0.000001} for n in gate.CASES]}}
    provenance={"modelId":gate.ID,"sourceRepository":"https://github.com/idealo/image-quality-assessment",
                "sourceRevision":gate.SOURCE,"sourcePath":"models/MobileNet/weights_mobilenet_aesthetic_0.07.hdf5",
                "converter":"teststrip-nima-keras216-canonical-v1","buildRevision":HEAD,"workflowRun":RUN}
    for f,d in (("reports/python.json",python),("reports/native.json",native),("data/NIMA-PROVENANCE.json",provenance)):
        (root/f).write_text(json.dumps(d))
    return python,native,provenance


class ProofGateTests(unittest.TestCase):
    def test_only_exact_successful_main_workflow_and_two_native_jobs(self):
        self.assertEqual(gate.inspect_run(workflow_run(), jobs(), HEAD, RUN),1)
        for key, bad in (("head_sha","b"*40),("head_branch","dot/fork"),("conclusion","failure"),
                         ("event","push"),("path",".github/workflows/other.yml")):
            data=workflow_run()
            data[key]=bad
            with self.subTest(key=key), self.assertRaises(ValueError):
                gate.inspect_run(data,jobs(),HEAD,RUN)
        bad=jobs()
        bad["jobs"][1]["conclusion"]="skipped"
        with self.assertRaises(ValueError):
            gate.inspect_run(workflow_run(),bad,HEAD,RUN)

    def test_provider_workflow_path_may_carry_only_its_exact_ref_suffix(self):
        manual = workflow_run()
        for suffix in ("", "@main", "@refs/heads/main"):
            self.assertEqual(gate.inspect_run({**manual, "path": gate.WORKFLOW + suffix}, jobs(), HEAD, RUN), 1)
        branch = f"dot/nima-qualify-{HEAD}"
        created = {**manual, "event": "create", "head_branch": branch,
                   "actor": {"login": "obra"}, "triggering_actor": {"login": "obra"}}
        for suffix in ("", "@" + branch, "@refs/heads/" + branch):
            self.assertEqual(gate.inspect_run({**created, "path": gate.WORKFLOW + suffix}, jobs(), HEAD, RUN), 1)
        for bad in ("@main", "@other", "@refs/tags/" + branch, "@" + branch + "-extra"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                gate.inspect_run({**created, "path": gate.WORKFLOW + bad}, jobs(), HEAD, RUN)

    def test_only_owner_created_exact_current_main_qualification_ref(self):
        data = workflow_run()
        data.update(event="create", head_branch=f"dot/nima-qualify-{HEAD}",
                    actor={"login": "obra"}, triggering_actor={"login": "obra"})
        self.assertEqual(gate.inspect_run(data, jobs(), HEAD, RUN), 1)
        for key, value in (
            ("head_branch", "main"),
            ("head_branch", "dot/nima-qualify-" + "b" * 40),
            ("head_branch", f"dot/nima-qualify-{HEAD}-extra"),
            ("head_branch", f"dot/nima-embed-{HEAD}-{RUN}"),
            ("head_branch", f"refs/tags/dot/nima-qualify-{HEAD}"),
            ("event", "push"),
            ("event", "pull_request_target"),
            ("event", "workflow_dispatch"),
            ("actor", {"login": "someone-else"}),
            ("actor", {}),
            ("triggering_actor", {"login": "someone-else"}),
            ("triggering_actor", {}),
            ("head_sha", "b" * 40),
            ("head_repository", {"full_name": "fork/photo-management"}),
            ("repository", {"full_name": "fork/photo-management"}),
        ):
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                gate.inspect_run({**data, key: value}, jobs(), HEAD, RUN)

    def test_only_exact_allowlisted_reports_with_frozen_positive_result(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d)/"mac"
            python,native,provenance=fixture_report(root,"macos-arm64")
            gate.check_reports(root,HEAD,RUN,"macos-arm64")
            with self.assertRaises(ValueError):
                gate.check_reports(root,HEAD,RUN,"linux-x86_64")
            (root/"unexpected.txt").write_text("refuse")
            with self.assertRaises(ValueError):
                gate.check_reports(root,HEAD,RUN,"macos-arm64")
            (root/"unexpected.txt").unlink()
            native["native"]["rows"][0]["distribution_max_error"]=2e-5
            (root/"reports/native.json").write_text(json.dumps(native))
            with self.assertRaises(ValueError):
                gate.check_reports(root,HEAD,RUN,"macos-arm64")
            native["native"]["rows"][0]["distribution_max_error"]=0.000001
            (root/"reports/native.json").write_text(json.dumps(native))
            python["rows"][1]["numpy_vs_frozen_logit"]=float("nan")
            (root/"reports/python.json").write_text(json.dumps(python))
            with self.assertRaises(ValueError):
                gate.check_reports(root,HEAD,RUN,"macos-arm64")
