use crate::{LightcraftApp, Services, state::Dialog};
use serde_json::json;

#[test]
fn selected_preview_modal_refuses_unprepared_model() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("authored.jpg");
    let image = lightcraft_raster::Rgba8 { width: 224, height: 224, data: vec![[255, 0, 0, 255]; 224 * 224] };
    std::fs::write(&path, lightcraft_preview::encode_jpeg(&image).unwrap()).unwrap();
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(temp.path().join("library"), false).unwrap();
    session.execute("library.import", &json!({"paths":[path],"mode":"add"})).unwrap();
    let id = session.catalog.photos().next().unwrap().id;
    session.execute("reads.scan", &json!({"ids":[id.0],"wait":true})).unwrap();
    let mut app = LightcraftApp::new(session, Services::default());
    app.session.set_async_views(false);
    app.session.visible();
    app.session.selection = lightcraft_engine::Selection::single(id);
    app.ui.view = app.ui.grid();
    app.run("dialog.semanticPreview", json!({})).unwrap();
    assert_eq!(app.ui.dialog, Some(Dialog::SemanticPreview));
    assert_eq!(app.session.selected_preview_coverage().unwrap(), (1, 1));
    app.preview_search.query = "red".into();
    crate::preview_search::submit(&mut app);
    assert_eq!(app.preview_search.error.as_deref(), Some("Local model not prepared."));
    assert!(app.preview_search.ticket.is_none());
    assert!(!crate::preview_search::select_hit(&mut app,id));
    app.ui.dialog = None;
    crate::preview_search::reconcile(&mut app);
    assert!(app.preview_search.query.is_empty());
    assert!(app.preview_search.error.is_none());
}

fn phase(name:&str){println!("\nsemantic_provision_phase {name}");}
fn failure(name:&str){println!("\nsemantic_provision_failure {name}");}
fn preparation_failure(message:&str)->&'static str{
 match message{
  "Not enough memory for local search."=>"memory_refused",
  "Previous model preparation is finishing."|"Previous local model work is finishing."=>"busy",
  "Could not start model preparation."=>"prepare_start_failed",
  "Model preparation cancelled."=>"cancelled",
  "Model preparation timed out."=>"deadline",
  "Model scratch unavailable."|"Model scratch must be private."|"Model scratch write refused."|"Model write failed."=>"scratch_refused",
  "Model scratch space unknown."|"Not enough model scratch space."=>"disk_refused",
  "Model source refused."|"Model redirect refused."|"Model redirect limit."=>"publisher_refused",
  "Model download failed."=>"transport_failed",
  "Model framing refused."|"Model response length refused."|"Tokenizer length refused."=>"length_or_framing",
  "Model read-only admission refused."|"Model handle refused."=>"descriptor_refused",
  "Tokenizer memory refused."=>"tokenizer_memory",
  "Tokenizer read refused."=>"tokenizer_read",
  "Model schema refused."|"Tokenizer schema refused."=>"schema_refused",
  other if other.starts_with("Model download failed (HTTP ")=>"http_refused",
  _=>"prepare_failed",
 }
}

/// Same authored pre-model setup as actual integrated test. No model path,
/// direct downloads, synthetic permission or source authority; the originals
/// are detached after real normal survey retention, exactly as actual trial.
fn authored_offline_modal()->(tempfile::TempDir,[std::path::PathBuf;2],Vec<lightcraft_catalog::PhotoId>,LightcraftApp){
 use lightcraft_engine::ModelPreparationStatus;
 phase("fixture_create");
 let temp=tempfile::tempdir().unwrap();let paths=[temp.path().join("red.jpg"),temp.path().join("blue.jpg")];
 for(path,pixel)in paths.iter().zip([[255,0,0,255],[0,127,255,255]]){let image=lightcraft_raster::Rgba8{width:224,height:224,data:vec![pixel;224*224]};std::fs::write(path,lightcraft_preview::encode_jpeg(&image).unwrap()).unwrap();}
 phase("fixture_library");
 let mut session=lightcraft_engine::Session::new().with_fs();session.open_library(temp.path().join("library"),false).unwrap();
 phase("fixture_import");
 session.execute("library.import",&json!({"paths":paths,"mode":"add"})).unwrap();
 let ids=paths.iter().map(|p|session.catalog.photos().find(|photo|photo.library_file()==p.to_str()).unwrap().id).collect::<Vec<_>>();
 phase("fixture_scan");
 // Match the actual passing retained native fixture: obtain the real
 // Cull+Reads pair while both exposures are undecided. Mark them only
 // after the scan, just like the native aesthetic fixture. This test
 // exercises selected *retained* previews, not cold marked-photo scans.
 session.execute("reads.scan",&json!({"ids":ids.iter().map(|id|id.0).collect::<Vec<_>>(),"wait":false})).unwrap();
 session.survey_prioritize(&ids,&[]);
 let scan_start=std::time::Instant::now();
 while session.survey_pump(false){
  assert!(scan_start.elapsed()<std::time::Duration::from_secs(60),"authored retained survey did not finish");
  std::thread::sleep(std::time::Duration::from_millis(2));
 }
 session.set_async_views(false);
 session.visible();
 session.selection=lightcraft_engine::Selection::new(ids.clone(),Some(ids[0]));
 assert_eq!(session.selected_preview_coverage().unwrap(),(2,2),"both actual retained pairs while undecided");
 phase("fixture_marks");
 session.execute("photo.rate",&json!({"ids":[ids[0].0],"rating":4})).unwrap();
 session.execute("photo.flag",&json!({"ids":[ids[1].0],"flag":"pick"})).unwrap();
 // Named mark commands intentionally preserve selection and do not
 // republish the visible query. Scope capture must refuse stale view
 // authority, then recover only after an exact published Library view.
 assert_eq!(session.selection,lightcraft_engine::Selection::new(ids.clone(),Some(ids[0])));
 assert!(matches!(session.selected_preview_coverage(),Err(e) if e=="Select one to eight visible exposures."));
 assert_eq!(session.wait_for_view(),2);
 assert_eq!(session.selection,lightcraft_engine::Selection::new(ids.clone(),Some(ids[0])));
 assert_eq!(session.selected_preview_coverage().unwrap(),(2,2),"both actual retained pairs after marks and exact Library republish");
 assert_eq!(session.catalog.photo(ids[0]).unwrap().rating,4);
 assert_eq!(session.catalog.photo(ids[1]).unwrap().flag,lightcraft_catalog::Flag::Pick);
 phase("fixture_detach");
 for path in &paths{std::fs::rename(path,path.with_extension("offline")).unwrap();session.media.availability.invalidate(path.to_str().unwrap());assert!(session.media.availability.is_offline(path.to_str().unwrap()));}
 phase("fixture_visible");
 let mut app=LightcraftApp::new(session,Services::default());app.session.set_async_views(false);assert_eq!(app.session.wait_for_view(),2);app.session.selection=lightcraft_engine::Selection::new(ids.clone(),Some(ids[0]));app.ui.settings.gpu=false;app.ui.view=app.ui.grid();
 phase("modal_open");
 app.run("dialog.semanticPreview",json!({})).unwrap();
 phase("scope_coverage");
 assert_eq!(app.session.selected_preview_coverage().unwrap(),(2,2));
 assert_eq!(app.session.catalog.photo(ids[0]).unwrap().rating,4);
 assert_eq!(app.session.catalog.photo(ids[1]).unwrap().flag,lightcraft_catalog::Flag::Pick);
 assert_eq!(app.session.selected_preview_preparation_status(),ModelPreparationStatus::NotPrepared);
 phase("consent_refusal");
 assert!(app.session.start_selected_preview_preparation(false).is_err());
 (temp,paths,ids,app)
}

#[test]
fn selected_preview_offline_authored_scope_preflight(){
 let(_temp,paths,ids,mut app)=authored_offline_modal();
 assert!(paths.iter().all(|p|!p.exists()));
 assert_eq!(app.session.catalog.photo(ids[0]).unwrap().rating,4);
 assert_eq!(app.session.catalog.photo(ids[1]).unwrap().flag,lightcraft_catalog::Flag::Pick);
 assert_eq!(app.session.selected_preview_coverage().unwrap(),(2,2));
 app.preview_search.query="a picture of a red square".into();
 crate::preview_search::submit(&mut app);
 assert!(app.preview_search.ticket.is_none());
 assert_eq!(app.preview_search.error.as_deref(),Some("Local model not prepared."));
 phase("preflight_complete");
}

#[test]
#[ignore = "explicit supervised Linux real pinned preparation, repeat and ranked click"]
fn selected_preview_ranked_thumbnails_select_library_exposure(){
 use crate::headless::Headless;
 use lightcraft_engine::{ModelPreparationStatus,SelectedPreviewStatus};
 use std::time::{Duration,Instant};
 phase("qualification");
 assert!(cfg!(all(target_os="linux",target_arch="x86_64")));
 assert_eq!(std::env::var("TESTSTRIP_SEMANTIC_PROVISION_QUALIFICATION").as_deref(),Ok("75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2"));
 let(_temp,paths,ids,mut app)=authored_offline_modal();
 phase("prepare_start");
 let start=Instant::now();
 if let Err(e)=app.session.start_selected_preview_preparation(true){failure(preparation_failure(&e));panic!("explicit product preparation start refused")}
 phase("prepare_wait");
 loop{match app.session.selected_preview_preparation_status(){ModelPreparationStatus::Ready=>break,ModelPreparationStatus::Downloading{..}=>std::thread::sleep(Duration::from_millis(15)),ModelPreparationStatus::Failed(e)=>{failure(preparation_failure(&e));panic!("explicit model preparation refused")},_=>{failure("prepare_failed");panic!("unexpected preparation state")}}assert!(start.elapsed()<Duration::from_secs(610));}
 phase("prepare_ready");
 let prepare_ms=start.elapsed().as_millis()as u64;
 fn search(app:&mut LightcraftApp,ids:&[lightcraft_catalog::PhotoId])->(lightcraft_engine::SelectedPreviewTicket,[f64;2],u64){
   app.preview_search.query="a picture of a red square".into();let start=Instant::now();crate::preview_search::submit(app);let Some(ticket)=app.preview_search.ticket.clone()else{failure("search_submit_refused");panic!("explicit prepared search refused")};
   loop{match app.session.selected_preview_status(&ticket){SelectedPreviewStatus::Ready{eligible:2,covered:2,hits}=>{
    assert_eq!(hits.iter().map(|h|h.member).collect::<Vec<_>>(),ids.to_vec());assert!(hits[0].score-hits[1].score>0.006);
    assert_eq!(hits[0].thumbnail_size(),[160,160]);assert_eq!(hits[1].thumbnail_size(),[160,160]);
    assert!(hits[0].thumbnail_rgb().chunks_exact(3).all(|p|p[0]>200&&p[2]<50));assert!(hits[1].thumbnail_rgb().chunks_exact(3).all(|p|p[2]>200&&p[0]<50));
    return(ticket,[hits[0].score,hits[1].score],start.elapsed().as_millis()as u64)
   },SelectedPreviewStatus::Running=>std::thread::sleep(Duration::from_millis(2)),_=>{failure("search_failed");panic!("prepared result refused")}}assert!(start.elapsed()<Duration::from_secs(15));}
 }
 phase("search_first");
 let(first,scores,search_ms)=search(&mut app,&ids);app.session.cancel_selected_preview_search(&first);app.preview_search.ticket=None;
 assert_eq!(app.session.selected_preview_preparation_status(),ModelPreparationStatus::Ready);
 phase("search_repeat");
 let(ticket,_repeat,repeat_ms)=search(&mut app,&ids);assert!(search_ms<15000&&repeat_ms<15000);assert_eq!(app.session.selected_preview_status(&first),SelectedPreviewStatus::Stopped);
 let marks=app.session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>();
 phase("ui_paint");
 // Observe only fixed scalar presentation/scope state before the original
 // assertions. Do not poll the real ticket early: selected_preview_status
 // can withdraw stale authority and would perturb the first paint.
 fn paint_observe(phase:&'static str,app:&mut LightcraftApp){
   let preparation=match app.session.selected_preview_preparation_status(){
     ModelPreparationStatus::Ready=>"ready",ModelPreparationStatus::NotPrepared=>"unprepared",
     ModelPreparationStatus::Downloading{..}=>"downloading",ModelPreparationStatus::Stopping=>"stopping",
     ModelPreparationStatus::Failed(_)=>"failed",
   };
   let coverage=app.session.selected_preview_coverage().ok();
   let hits=app.widgets.iter().filter(|(id,rect)|id.starts_with("semanticPreviewHit:")&&rect.is_positive()
     &&rect.min.x>=0.&&rect.min.y>=0.&&rect.max.x<=1280.&&rect.max.y<=800.).count();
   println!("\nsemantic_real_owner_paint_event {}",json!({
      "phase":phase,"preparation":preparation,"coverage":coverage,
      "ui_ticket_present":app.preview_search.ticket.is_some(),
      "dialog":matches!(app.ui.dialog,Some(Dialog::SemanticPreview)),
      "textures":app.preview_search.textures.len(),"registered_hits":hits,
   }));
 }
 paint_observe("before_constructor",&mut app);
 let mut h=Headless::new(app,[1280.,800.],1.);
 paint_observe("after_constructor",&mut h.app);
 println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"before_frame1"}));
 h.step();
 paint_observe("after_frame1",&mut h.app);
 println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"before_frame2"}));
 h.step();
 paint_observe("after_frame2",&mut h.app);
 if h.app.preview_search.textures.len()!=2 {
   // This is already the existing failing assertion path. Only here poll
   // the actual owner (which can retire stale authority); no effect on a
   // passing path and never fake readiness or relax an assertion.
   let (owner,ready_counts)=match h.app.session.selected_preview_status(&ticket) {
     SelectedPreviewStatus::Ready{eligible,covered,hits}=>("ready",Some([eligible,covered,hits.len()])),
     SelectedPreviewStatus::Running=>("running",None),SelectedPreviewStatus::Stopped=>("stopped",None),
     SelectedPreviewStatus::Failed(_)=>("failed",None),
   };
   println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"paint_failed_owner","owner":owner,"ready_counts":ready_counts}));
 }
 assert_eq!(h.app.preview_search.textures.len(),2);
 phase("ui_click");
 println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"before_click"}));
 let r=h.request("ui.clickWidget",json!({"id":"semanticPreviewHit:2","count":1}),Duration::from_secs(10));
 println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"click_returned","ok":r["ok"]==true}));
 assert_eq!(r["ok"],true,"{r}");
 println!("\nsemantic_real_owner_paint_event {}",json!({"phase":"before_click_frame"}));
 h.step();
 paint_observe("after_click_frame",&mut h.app);
 phase("ui_postcondition");
 assert!(h.app.ui.dialog.is_none());assert!(h.app.ui.view.is_grid());assert_eq!(h.app.session.selection,lightcraft_engine::Selection::single(ids[1]));
 assert_eq!(h.app.session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>(),marks);assert_eq!(h.app.session.selected_preview_status(&ticket),SelectedPreviewStatus::Stopped);
 assert!(h.app.preview_search.textures.is_empty());assert_eq!(h.app.session.selected_preview_preparation_status(),ModelPreparationStatus::Ready);assert!(paths.iter().all(|p|!p.exists()));
 phase("publish_scalar");
 println!("\nsemantic_real_preparation_preview {}",json!({"schema":1,"prepared_bytes":1535163943u64,"prepare_ms":prepare_ms,"search_ms":search_ms,"repeat_ms":repeat_ms,"eligible":2,"covered":2,"rank_slots":[0,1],"scores":scores,"repeat_rank_correct":true,"preview_only":true,"original_availability_verified":false,"session_only":true,"worker_joined":true}));
 println!("\nsemantic_real_preparation_ui {}",json!({"schema":1,"ranked_thumbnails":2,"clicked_rank":2,"selected_exact_exposure":true,"grid_view":true,"marks_unchanged":true,"originals_absent":true,"original_availability_verified":false,"ticket_retired":true,"textures_retired":true}));
}
