//! Model manager command-level acceptance; no downloads in these tests.
use crate::Session;
use serde_json::{Value, json};

#[test]
fn recommended_models_are_one_read_only_exact_plan_and_do_not_download() {
    let home = super::TestDir::new("ai-models");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.set_denoise_models_dir(Some(home.join("denoise")));
    let snapshot = s.execute("ai.models.list", &json!({})).unwrap();
    assert_eq!(snapshot["schema"], 1);
    assert_eq!(snapshot["batch"]["state"], "idle");
    let items = snapshot["recommendedPlan"]["items"].as_array().unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(items[0]["id"], "yunet-2023mar");
    #[cfg(all(not(target_arch = "wasm32"), feature = "rawnind-model"))]
    assert_eq!(snapshot["recommendedPlan"]["totalBytes"], 31_289_675);
    #[cfg(all(not(target_arch = "wasm32"), not(feature = "rawnind-model")))]
    assert_eq!(snapshot["recommendedPlan"]["totalBytes"], 232_589);
    assert!(items.iter().all(|item| item["id"] != "sface-2021dec" && item["id"] != "auraface-v1"));
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(s.denoise.downloads.snapshot().is_empty());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn recommends_only_exact_offered_models_and_requires_acknowledgement() {
    let home = super::TestDir::new("ai-models");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.set_denoise_models_dir(Some(home.join("denoise")));
    let snapshot = s.execute("ai.models.list", &json!({})).unwrap();
    let plan = snapshot["recommendedPlan"].clone();
    assert!(s.execute("ai.models.setup", &json!({"plan":plan})).is_err());
    let mut altered = plan.clone();
    altered["items"][0]["sourceUrl"] = Value::String("https://example.invalid/model.onnx".into());
    assert!(s.execute("ai.models.setup", &json!({"plan":altered,"acknowledged":true})).is_err());
    let mut altered = plan.clone();
    altered["items"][0]["id"] = Value::String("sface-2021dec".into());
    assert!(s.execute("ai.models.setup", &json!({"plan":altered,"acknowledged":true})).is_err());
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(s.denoise.downloads.snapshot().is_empty());
    assert_eq!(s.execute("ai.models.list", &json!({})).unwrap()["batch"]["state"], "idle");
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn accepted_batch_can_cancel_before_logic_tick_without_fetch_or_activation() {
    let home = super::TestDir::new("ai-models");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.set_denoise_models_dir(Some(home.join("denoise")));
    let plan = s.execute("ai.models.list", &json!({})).unwrap()["recommendedPlan"].clone();
    s.execute("ai.models.setup", &json!({"plan":plan,"acknowledged":true})).unwrap();
    s.execute("ai.models.setup", &json!({"plan":plan,"acknowledged":true})).unwrap();
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(s.denoise.downloads.snapshot().is_empty());
    for command in ["faces.models.download", "faces.models.remove", "faces.models.downloadCancel"] {
        let error = s.execute(command, &json!({"id":"yunet-2023mar","acknowledged":true})).unwrap_err().to_string();
        assert!(error.contains("reserved by AI Models"), "{command}: {error}");
    }
    #[cfg(feature = "rawnind-model")]
    for command in ["denoise.models.download", "denoise.models.remove", "denoise.models.downloadCancel"] {
        let error = s.execute(command, &json!({"id":"rawnind-bayer-rawmakase","acknowledged":true})).unwrap_err().to_string();
        assert!(error.contains("reserved by AI Models"), "{command}: {error}");
    }
    assert!(s.execute("faces.models.downloadCancel", &json!({"id":"sface-2021dec"})).is_ok());
    s.execute("ai.models.cancel", &json!({})).unwrap();
    assert_eq!(s.execute("ai.models.list", &json!({})).unwrap()["batch"]["state"], "cancelled");
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(s.denoise.downloads.snapshot().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
fn approval_for(s: &Session, id: &str) -> Value {
    s.ai_models_snapshot()["approvalOffers"].as_array().unwrap().iter().find(|entry| entry["offer"]["id"] == id).unwrap().clone()
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn selected_approval_is_exact_subset_not_all_missing() {
    let home = super::TestDir::new("ai-model-selected");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.set_denoise_models_dir(Some(home.join("denoise")));
    let item = approval_for(&s, "yunet-2023mar");
    let p = json!({"schema":1,"items":[item],"acknowledged":true});
    let batch = s.execute("ai.models.approveSelected", &p).unwrap();
    assert_eq!(batch["state"], "running");
    assert_eq!(batch["total"], 1);
    assert_eq!(batch["totalBytes"], 232_589);
    assert_eq!(s.execute("ai.models.approveSelected", &p).unwrap(), batch);
    assert!(s.ai_models.holds("yunet-2023mar"));
    assert!(!s.ai_models.holds("rawnind-bayer-rawmakase"));
    assert!(s.face_downloads.snapshot().is_empty() && s.denoise.downloads.snapshot().is_empty());
    assert!(!home.join("faces").exists() && !home.join("denoise").exists());
    s.execute("ai.models.cancel", &json!({})).unwrap();
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn invalid_selected_tail_leaves_every_domain_untouched() {
    let home = super::TestDir::new("ai-model-bad-selected");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.set_denoise_models_dir(Some(home.join("denoise")));
    let item = approval_for(&s, "yunet-2023mar");
    let mut wrong = item.clone();
    wrong["offer"]["sourceUrl"] = json!("https://example.invalid/");
    for p in [
        json!({"schema":1,"items":[item,"bad"],"acknowledged":true}),
        json!({"schema":1,"items":[item,item],"acknowledged":true}),
        json!({"schema":1,"items":[wrong],"acknowledged":true}),
        json!({"schema":1,"items":[item],"acknowledged":false}),
        json!({"schema":1,"items":[item],"acknowledged":true,"extra":0}),
    ] {
        assert!(s.execute("ai.models.approveSelected", &p).is_err());
        assert_eq!(s.ai_models_snapshot()["batch"]["state"], "idle");
        assert_eq!(s.ai_models_snapshot()["aesthetics"]["sessionAccepted"], false);
        assert!(s.face_downloads.snapshot().is_empty() && s.denoise.downloads.snapshot().is_empty());
    }
    assert!(!home.join("faces").exists() && !home.join("denoise").exists());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn stale_selected_offer_does_not_replace_another_installed_version() {
    let home = super::TestDir::new("ai-model-stale-selected");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    let item = approval_for(&s, "yunet-2023mar");
    let folder = home.join("faces/yunet-2023mar");
    std::fs::create_dir_all(&folder).unwrap();
    let mut old = lightcraft_faces::known::yunet();
    old.version = "older-version".into();
    std::fs::write(folder.join("face-model.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    std::fs::write(folder.join("model.onnx"), b"metadata-only fixture").unwrap();
    assert!(s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true})).is_err());
    assert_eq!(s.ai_models_snapshot()["batch"]["state"], "idle");
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(folder.join("model.onnx").is_file());
    assert!(folder.join("face-model.json").is_file());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn nima_acceptance_is_inert_until_explicit_session_enable() {
    use crate::AestheticStatus;
    let mut s = Session::new();
    let id = "idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1";
    assert!(s.execute("ai.models.enableAesthetics", &json!({})).is_err());
    if !crate::embedded_aesthetic_available() {
        assert!(!s.ai_models_snapshot()["approvalOffers"].as_array().unwrap().iter().any(|row| row["offer"]["id"] == id));
        return;
    }
    let item = approval_for(&s, id);
    let mut wrong = item.clone();
    wrong["offer"]["version"] = json!("wrong");
    assert!(s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item,wrong],"acknowledged":true})).is_err());
    assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
    s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true})).unwrap();
    assert_eq!(s.ai_models_snapshot()["aesthetics"]["sessionAccepted"], true);
    assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
    assert!(!s.aesthetic_pump());
    assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
    assert!(s.face_downloads.snapshot().is_empty() && s.denoise.downloads.snapshot().is_empty());
    s.execute("ai.models.enableAesthetics", &json!({})).unwrap();
    assert_eq!(s.aesthetic_status(), AestheticStatus::Loading);
    s.execute("ai.models.disableAesthetics", &json!({})).unwrap();
    assert_eq!(s.aesthetic_status(), AestheticStatus::Off);
    assert_eq!(s.ai_models_snapshot()["aesthetics"]["sessionAccepted"], false);
    assert!(s.execute("ai.models.enableAesthetics", &json!({})).is_err());
    assert_eq!(Session::new().ai_models_snapshot()["aesthetics"]["sessionAccepted"], false);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn unqualified_recognition_is_visible_but_not_a_built_in_approval() {
    let home = super::TestDir::new("optional-model-selected");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    let snap = s.ai_models_snapshot();
    for manifest in [lightcraft_faces::known::sface(), lightcraft_faces::known::auraface()] {
        let id = &manifest.id;
        assert!(!snap["recommendedPlan"]["items"].as_array().unwrap().iter().any(|r| r["id"] == *id));
        assert!(!snap["approvalOffers"].as_array().unwrap().iter().any(|r| r["offer"]["id"] == *id));
        assert!(snap["models"].as_array().unwrap().iter().any(|r| r["id"] == *id && r["state"] == "unavailable"));
        let descriptor = lightcraft_faces::known::download(id).unwrap();
        let item = json!({"offer":{"id":id,"version":manifest.version,"sourceUrl":descriptor.url,"sizeBytes":descriptor.size_bytes,"licence":manifest.licence},"action":"installOnly"});
        for items in [vec![item.clone()], vec![approval_for(&s, "yunet-2023mar"), item]] {
            assert!(s.execute("ai.models.approveSelected", &json!({"schema":1,"items":items,"acknowledged":true})).is_err());
            assert_eq!(s.ai_models_snapshot()["batch"]["state"], "idle");
            assert!(s.face_downloads.snapshot().is_empty());
        }
    }
    assert!(!home.join("faces").exists());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn accepted_model_queue_refuses_another_version_that_appears_before_the_first_pump() {
    let home = super::TestDir::new("ai-model-race-selected");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    let item = approval_for(&s, "yunet-2023mar");
    s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true})).unwrap();
    let folder = home.join("faces/yunet-2023mar");
    std::fs::create_dir_all(&folder).unwrap();
    let mut wrong = lightcraft_faces::known::yunet();
    wrong.version = "older-version".into();
    std::fs::write(folder.join("face-model.json"), serde_json::to_vec(&wrong).unwrap()).unwrap();
    std::fs::write(folder.join("model.onnx"), b"metadata-only fixture").unwrap();
    assert!(s.ai_models_pump());
    assert_eq!(s.ai_models_snapshot()["batch"]["state"], "failed");
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(folder.join("model.onnx").is_file());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn durable_selected_approval_is_retry_only_after_cancel_and_reopen() {
    let home = super::TestDir::new("model-approval-cancel");
    let path = home.join("config/ai-models-consent.json");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.configure_ai_model_approvals(Some(path.clone()));
    assert!(!path.exists());
    let item = approval_for(&s, "yunet-2023mar");
    s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true,"remember":["yunet-2023mar"]})).unwrap();
    let snap = s.ai_models_snapshot();
    let saved = snap["rememberedApprovals"].as_array().unwrap().iter().find(|r| r["id"] == "yunet-2023mar").unwrap();
    assert_eq!(saved["acceptedExact"], true);
    assert_eq!(saved["retryRequired"], true);
    assert!(path.is_file() && s.face_downloads.snapshot().is_empty());
    s.execute("ai.models.cancel", &json!({})).unwrap();
    drop(s);
    let mut cold = Session::new();
    cold.face_models_dir = Some(home.join("faces"));
    cold.configure_ai_model_approvals(Some(path));
    assert!(!cold.ai_models_pump());
    assert_eq!(cold.execute("ai.models.ensure", &json!({"id":"yunet-2023mar"})).unwrap()["state"], "retryRequired");
    assert_eq!(cold.ai_models_snapshot()["batch"]["state"], "idle");
    assert!(cold.face_downloads.snapshot().is_empty());
    cold.execute("ai.models.forgetApproval", &json!({"id":"yunet-2023mar"})).unwrap();
    assert_eq!(cold.execute("ai.models.ensure", &json!({"id":"yunet-2023mar"})).unwrap()["state"], "needsApproval");
}
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn remembered_ids_must_be_exact_selected_downloads() {
    let home = super::TestDir::new("model-approval-invalid");
    let path = home.join("config/ai-models-consent.json");
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.configure_ai_model_approvals(Some(path.clone()));
    let item = approval_for(&s, "yunet-2023mar");
    for remember in [
        json!(["rawnind-bayer-rawmakase"]),
        json!(["yunet-2023mar", "yunet-2023mar"]),
        json!(["idealo-nima-mobilenetv1-aesthetic-keras216-canonical-v1"]),
    ] {
        assert!(s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true,"remember":remember})).is_err());
        assert!(!path.exists());
        assert_eq!(s.ai_models_snapshot()["batch"]["state"], "idle");
        assert!(s.face_downloads.snapshot().is_empty());
    }
}
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn failed_approval_storage_does_not_queue_or_accept_anything() {
    let home = super::TestDir::new("model-approval-blocked");
    let occupied = home.join("not-a-directory");
    std::fs::write(&occupied, b"fixture").unwrap();
    let mut s = Session::new();
    s.face_models_dir = Some(home.join("faces"));
    s.configure_ai_model_approvals(Some(occupied.join("ai-models-consent.json")));
    let item = approval_for(&s, "yunet-2023mar");
    assert!(s.execute("ai.models.approveSelected", &json!({"schema":1,"items":[item],"acknowledged":true,"remember":["yunet-2023mar"]})).is_err());
    assert_eq!(s.ai_models_snapshot()["batch"]["state"], "idle");
    assert_eq!(s.ai_models_snapshot()["aesthetics"]["sessionAccepted"], false);
    assert!(s.face_downloads.snapshot().is_empty());
}

#[test]
#[cfg(all(feature = "sam", not(target_arch = "wasm32")))]
fn configured_sam_receipt_is_private_and_refuses_stale_source_before_transfer() {
    let d = super::TestDir::new("sam-approved-config");
    let mut s = Session::new();
    let config = d.join("mirrors.txt");
    let local = d.join("private-source");
    std::fs::write(&config, local.to_string_lossy().as_bytes()).unwrap();
    s.segmenter.mirrors_file = Some(config.clone());
    s.segmenter.dir = Some(d.join("sam3"));
    let offer = s.ai_models_prepare_sam().unwrap();
    assert!(!offer.safe_summary().to_string().contains("private-source"));
    assert!(s.ai_models_accept_sam(offer, false).is_err());
    assert!(!s.segmenter.download_status().running);
    let offer = s.ai_models_prepare_sam().unwrap();
    std::fs::write(&config, d.join("different-source").to_string_lossy().as_bytes()).unwrap();
    assert!(s.ai_models_accept_sam(offer, true).is_err());
    assert!(!s.segmenter.download_status().running);
    assert!(!d.join("sam3").exists());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn configured_catalog_review_does_not_expose_signed_source_or_accept_changed_terms() {
    let d = super::TestDir::new("private-face-catalog-approval");
    let root = d.join("models");
    std::fs::create_dir_all(&root).unwrap();
    let mut s = Session::new();
    s.face_models_dir = Some(root.clone());
    let mut entry = json!({"id":"my-private-model","name":"Private model","version":"1","role":"embedder","url":"https://example.invalid/private/weights.onnx?token=secret-value","sha256":"1".repeat(64),"sizeBytes":1000,"licence":{"name":"Research only","commercial":"no","notice":"Not for commercial use"},"output":{"kind":"embedding","dim":64},"provenance":"Authored metadata fixture"});
    let config = root.join("catalog.json");
    std::fs::write(&config, json!({"models":[entry]}).to_string()).unwrap();
    let offer = s.ai_models_prepare_catalog("my-private-model").unwrap();
    let summary = offer.safe_summary();
    assert_eq!(summary["licence"]["commercial"], "no");
    assert!(!summary.to_string().contains("secret-value"));
    assert!(!summary.to_string().contains("private/weights"));
    assert!(s.ai_models_accept_catalog(offer, false).is_err());
    assert!(s.face_downloads.snapshot().is_empty());
    let offer = s.ai_models_prepare_catalog("my-private-model").unwrap();
    entry["licence"]["notice"] = json!("Changed terms");
    std::fs::write(&config, json!({"models":[entry]}).to_string()).unwrap();
    assert!(s.ai_models_accept_catalog(offer, true).is_err());
    assert!(s.face_downloads.snapshot().is_empty());
    assert!(!root.join(".downloads").exists());
    assert!(s.ai_models_prepare_catalog("https://example.invalid/rogue").is_err());
}
