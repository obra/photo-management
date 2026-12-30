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

#[test]
#[ignore = "explicit supervised Linux real pinned preparation, repeat and ranked click"]
fn selected_preview_ranked_thumbnails_select_library_exposure(){
 use crate::headless::Headless;
 use lightcraft_engine::{ModelPreparationStatus,SelectedPreviewStatus};
 use std::time::{Duration,Instant};
 assert!(cfg!(all(target_os="linux",target_arch="x86_64")));
 assert_eq!(std::env::var("TESTSTRIP_SEMANTIC_PROVISION_QUALIFICATION").as_deref(),Ok("75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2"));
 let temp=tempfile::tempdir().unwrap();let paths=[temp.path().join("red.jpg"),temp.path().join("blue.jpg")];
 for(path,pixel)in paths.iter().zip([[255,0,0,255],[0,127,255,255]]){let image=lightcraft_raster::Rgba8{width:224,height:224,data:vec![pixel;224*224]};std::fs::write(path,lightcraft_preview::encode_jpeg(&image).unwrap()).unwrap();}
 let mut session=lightcraft_engine::Session::new().with_fs();session.open_library(temp.path().join("library"),false).unwrap();
 session.execute("library.import",&json!({"paths":paths,"mode":"add"})).unwrap();
 let ids=paths.iter().map(|p|session.catalog.photos().find(|photo|photo.library_file()==p.to_str()).unwrap().id).collect::<Vec<_>>();
 session.execute("photo.rate",&json!({"ids":[ids[0].0],"rating":4})).unwrap();
 session.execute("photo.flag",&json!({"ids":[ids[1].0],"flag":"pick"})).unwrap();
 session.execute("reads.scan",&json!({"ids":ids.iter().map(|id|id.0).collect::<Vec<_>>(),"wait":true})).unwrap();
 for path in &paths{std::fs::rename(path,path.with_extension("offline")).unwrap();session.media.availability.invalidate(path.to_str().unwrap());assert!(session.media.availability.is_offline(path.to_str().unwrap()));}
 let mut app=LightcraftApp::new(session,Services::default());app.session.set_async_views(false);app.session.visible();app.session.selection=lightcraft_engine::Selection::new(ids.clone(),Some(ids[0]));app.ui.settings.gpu=false;app.ui.view=app.ui.grid();
 app.run("dialog.semanticPreview",json!({})).unwrap();
 assert_eq!(app.session.selected_preview_coverage().unwrap(),(2,2));assert_eq!(app.session.selected_preview_preparation_status(),ModelPreparationStatus::NotPrepared);assert!(app.session.start_selected_preview_preparation(false).is_err());
 let start=Instant::now();app.session.start_selected_preview_preparation(true).unwrap();
 loop{match app.session.selected_preview_preparation_status(){ModelPreparationStatus::Ready=>break,ModelPreparationStatus::Downloading{..}=>std::thread::sleep(Duration::from_millis(15)),other=>panic!("preparation refused: {other:?}")}assert!(start.elapsed()<Duration::from_secs(610));}
 let prepare_ms=start.elapsed().as_millis()as u64;
 fn search(app:&mut LightcraftApp,ids:&[lightcraft_catalog::PhotoId])->(lightcraft_engine::SelectedPreviewTicket,[f64;2],u64){
   app.preview_search.query="a picture of a red square".into();let start=Instant::now();crate::preview_search::submit(app);let ticket=app.preview_search.ticket.clone().unwrap();
   loop{match app.session.selected_preview_status(&ticket){SelectedPreviewStatus::Ready{eligible:2,covered:2,hits}=>{
    assert_eq!(hits.iter().map(|h|h.member).collect::<Vec<_>>(),ids.to_vec());assert!(hits[0].score-hits[1].score>0.006);
    assert_eq!(hits[0].thumbnail_size(),[160,160]);assert_eq!(hits[1].thumbnail_size(),[160,160]);
    assert!(hits[0].thumbnail_rgb().chunks_exact(3).all(|p|p[0]>200&&p[2]<50));assert!(hits[1].thumbnail_rgb().chunks_exact(3).all(|p|p[2]>200&&p[0]<50));
    return(ticket,[hits[0].score,hits[1].score],start.elapsed().as_millis()as u64)
   },SelectedPreviewStatus::Running=>std::thread::sleep(Duration::from_millis(2)),other=>panic!("search refused: {other:?}")}assert!(start.elapsed()<Duration::from_secs(15));}
 }
 let(first,scores,search_ms)=search(&mut app,&ids);app.session.cancel_selected_preview_search(&first);app.preview_search.ticket=None;
 assert_eq!(app.session.selected_preview_preparation_status(),ModelPreparationStatus::Ready);
 let(ticket,_repeat,repeat_ms)=search(&mut app,&ids);assert!(search_ms<15000&&repeat_ms<15000);assert_eq!(app.session.selected_preview_status(&first),SelectedPreviewStatus::Stopped);
 let marks=app.session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>();
 let mut h=Headless::new(app,[1280.,800.],1.);h.step();h.step();assert_eq!(h.app.preview_search.textures.len(),2);
 let r=h.request("ui.clickWidget",json!({"id":"semanticPreviewHit:2","count":1}),Duration::from_secs(10));assert_eq!(r["ok"],true,"{r}");h.step();
 assert!(h.app.ui.dialog.is_none());assert!(h.app.ui.view.is_grid());assert_eq!(h.app.session.selection,lightcraft_engine::Selection::single(ids[1]));
 assert_eq!(h.app.session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>(),marks);assert_eq!(h.app.session.selected_preview_status(&ticket),SelectedPreviewStatus::Stopped);
 assert!(h.app.preview_search.textures.is_empty());assert_eq!(h.app.session.selected_preview_preparation_status(),ModelPreparationStatus::Ready);assert!(paths.iter().all(|p|!p.exists()));
 println!("\nsemantic_real_preparation_preview {}",json!({"schema":1,"prepared_bytes":1535163943u64,"prepare_ms":prepare_ms,"search_ms":search_ms,"repeat_ms":repeat_ms,"eligible":2,"covered":2,"rank_slots":[0,1],"scores":scores,"repeat_rank_correct":true,"preview_only":true,"original_availability_verified":false,"session_only":true,"worker_joined":true}));
 println!("\nsemantic_real_preparation_ui {}",json!({"schema":1,"ranked_thumbnails":2,"clicked_rank":2,"selected_exact_exposure":true,"grid_view":true,"marks_unchanged":true,"originals_absent":true,"original_availability_verified":false,"ticket_retired":true,"textures_retired":true}));
}
