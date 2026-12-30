use super::*;
use std::sync::mpsc::{Receiver, Sender, channel};

struct Toy {
    first: PhotoId,
    entered: Option<Sender<()>>,
    release: Option<Receiver<()>>,
}
impl Math for Toy {
    fn image(&mut self, id: PhotoId, _: &PreviewInput) -> Result<[f32; DIM], Refusal> {
        if let Some(entered) = self.entered.take() {
            entered.send(()).map_err(|_| Refusal::Stale)?;
            self.release.take().ok_or(Refusal::Stale)?.recv_timeout(Duration::from_secs(5)).map_err(|_| Refusal::Stale)?;
        }
        let mut v = [0.; DIM];
        v[usize::from(id != self.first)] = 1.;
        Ok(v)
    }
    fn text(&mut self, _: &str) -> Result<[f32; DIM], Refusal> {
        let mut v = [0.; DIM];
        v[0] = 1.;
        Ok(v)
    }
}

fn simple(first: PhotoId) -> impl FnOnce() -> Toy + Send + 'static {
    move || Toy { first, entered: None, release: None }
}
fn wait_join(session: &mut Session) {
    let start = Instant::now();
    while session.preview_owner.flight.is_some() {
        assert!(start.elapsed() < Duration::from_secs(5));
        session.preview_owner.reap();
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(crate) fn actual_retained_worker_lifecycle(session: &mut Session, members: [PhotoId; 2]) -> Result<(), String> {
    let (entered, began) = channel();
    let (release, blocked) = channel();
    let first = members[0];
    assert!(session.start_selected_preview_search("red", false).is_err());
    assert!(matches!(session.start_selected_preview_search("red", true), Err(e) if e == "Local model not prepared."));
    let old = session.start_preview_with("red", move || Toy { first, entered: Some(entered), release: Some(blocked) })?;
    // Command has returned while real worker is still deliberately blocked.
    began.recv_timeout(Duration::from_secs(5)).map_err(|_| "worker did not enter")?;
    assert_eq!(session.selected_preview_status(&old), SelectedPreviewStatus::Running);
    session.cancel_selected_preview_search(&old);
    assert_eq!(session.selected_preview_status(&old), SelectedPreviewStatus::Stopped);
    assert!(session.start_preview_with("red", simple(first)).is_err(), "cancel must retain flight slot");
    release.send(()).map_err(|_| "release worker")?;
    wait_join(session);
    let new = session.start_preview_with("red", simple(first))?;
    session.cancel_selected_preview_search(&old);
    assert_eq!(session.selected_preview_status(&old), SelectedPreviewStatus::Stopped);
    wait_join(session);
    let SelectedPreviewStatus::Ready{eligible:2,covered:2,hits}=session.selected_preview_status(&new) else{panic!("expected actual retained hits")};
    assert_eq!(hits.iter().map(|h|(h.member,h.score)).collect::<Vec<_>>(),vec![(first,1.),(members[1],0.)]);
    assert_eq!(hits[0].thumbnail_size(),[160,160]);
    assert!(hits[0].thumbnail_rgb().chunks_exact(3).all(|p|p[0]>200&&p[2]<50));
    assert!(hits[1].thumbnail_rgb().chunks_exact(3).all(|p|p[2]>200&&p[0]<50));
    assert!(session.select_selected_preview_hit(&old,first).is_err());
    assert!(session.select_selected_preview_hit(&new,PhotoId(u64::MAX)).is_err());
    // Observe changed selection and restore exact saved clone: never revive.
    let saved = session.selection.clone();
    session.selection = crate::Selection::single(members[1]);
    assert_eq!(session.selected_preview_status(&new), SelectedPreviewStatus::Stopped);
    session.selection = saved;
    assert_eq!(session.selected_preview_status(&new), SelectedPreviewStatus::Stopped);
    let command = session.start_preview_with("red", simple(first))?;
    session.execute_fn("fixture.command", |_| Ok(serde_json::Value::Null)).map_err(|e| e.to_string())?;
    wait_join(session);
    assert_eq!(session.selected_preview_status(&command), SelectedPreviewStatus::Stopped);
    let marks=session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>();
    let click=session.start_preview_with("red",simple(first))?;wait_join(session);
    session.select_selected_preview_hit(&click,members[1])?;
    assert_eq!(session.selection,crate::Selection::single(members[1]));
    assert_eq!(session.selected_preview_status(&click),SelectedPreviewStatus::Stopped);
    assert!(session.select_selected_preview_hit(&click,first).is_err());
    assert_eq!(session.catalog.photos().map(|p|(p.id,p.flag,p.rating)).collect::<Vec<_>>(),marks);
    assert_eq!(session.survey.decoded,2);
    Ok(())
}

/// Actual approved same-run staged research model (not a product receipt)
/// through the identical asynchronous owner and worker used by the modal.
pub(crate) fn actual_retained_worker_model(
    session: &mut Session,
    members: [PhotoId; 2],
    source: super::super::authored_probe::ResearchSource,
) -> Result<(), String> {
    use super::super::{authored_probe::authored_phase, provider::research_memory_admission};
    use std::sync::Mutex;
    #[derive(Default)]
    struct Timing {
        image_load: u64,
        image: [u64; 2],
        tokenizer: u64,
        text_load: u64,
        text: u64,
    }
    struct Research {
        source: super::super::authored_probe::ResearchSource,
        members: [PhotoId; 2],
        image: Option<QualificationTower>,
        timing: Arc<Mutex<Timing>>,
    }
    fn ms(d: Duration) -> u64 {
        d.as_millis().min(u128::from(u64::MAX)) as u64
    }
    impl Math for Research {
        fn image(&mut self, id: PhotoId, input: &PreviewInput) -> Result<[f32; DIM], Refusal> {
            let slot = self.members.iter().position(|&m| m == id).ok_or(Refusal::OutsideScope)?;
            if input.size != [224, 224] {
                return Err(Refusal::NoWitness);
            }
            if self.image.is_none() {
                let start = Instant::now();
                authored_phase("memory_admission");
                let budget = research_memory_admission().ok_or(Refusal::Capacity)?;
                authored_phase("image_load");
                self.image = Some(self.source.load_tower(Tower::Image, budget).map_err(|_| Refusal::BadVector)?);
                self.timing.lock().map_err(|_| Refusal::Stale)?.image_load = ms(start.elapsed());
            }
            let start = Instant::now();
            self.source.write_private(if slot == 0 { "red.rgb" } else { "blue.rgb" }, &input.rgb).map_err(|_| Refusal::NoWitness)?;
            authored_phase("image_inference");
            let v = self.image.as_ref().ok_or(Refusal::Inactive)?.image_embedding(&input.image).map_err(|_| Refusal::BadVector)?;
            self.timing.lock().map_err(|_| Refusal::Stale)?.image[slot] = ms(start.elapsed());
            Ok(*v.values())
        }
        fn text(&mut self, query: &str) -> Result<[f32; DIM], Refusal> {
            drop(self.image.take());
            let start = Instant::now();
            authored_phase("text_prepare");
            let tokens = self.source.prepare_query(query).map_err(|_| Refusal::BadQuery)?;
            self.timing.lock().map_err(|_| Refusal::Stale)?.tokenizer = ms(start.elapsed());
            let start = Instant::now();
            authored_phase("memory_admission");
            let budget = research_memory_admission().ok_or(Refusal::Capacity)?;
            authored_phase("text_load");
            let tower = self.source.load_tower(Tower::Text, budget).map_err(|_| Refusal::BadVector)?;
            self.timing.lock().map_err(|_| Refusal::Stale)?.text_load = ms(start.elapsed());
            let start = Instant::now();
            authored_phase("text_inference");
            let v = tower.text_embedding(&tokens).map_err(|_| Refusal::BadVector)?;
            self.timing.lock().map_err(|_| Refusal::Stale)?.text = ms(start.elapsed());
            self.source.write_private("sizes.json", b"[[224,224],[224,224]]").map_err(|_| Refusal::NoWitness)?;
            Ok(*v.values())
        }
    }
    let timing = Arc::new(Mutex::new(Timing::default()));
    let recorded = timing.clone();
    let start = Instant::now();
    authored_phase("retained_rank");
    let ticket = session.start_preview_with("a picture of a red square", move || Research { source, members, image: None, timing: recorded })?;
    let hits = loop {
        match session.selected_preview_status(&ticket) {
            SelectedPreviewStatus::Running => std::thread::sleep(Duration::from_millis(2)),
            SelectedPreviewStatus::Ready { eligible, covered, hits } if eligible == 2 && covered == 2 => break hits,
            other => return Err(format!("retained worker did not publish: {other:?}")),
        }
    };
    authored_phase("publish_scalar");
    assert!(session.preview_owner.flight.is_none(), "actual join before publication");
    session.cancel_selected_preview_search(&ticket);
    let elapsed = ms(start.elapsed());
    if elapsed >= 15000 {
        return Err("retained worker elapsed refused".into());
    }
    let mut rank_slots = [0usize; 2];
    let mut scores = [0.; 2];
    for (slot, hit) in hits.into_iter().enumerate() {
        let i = members.iter().position(|&m| m == hit.member).ok_or("unexpected member")?;
        rank_slots[slot] = i;
        scores[i] = hit.score;
    }
    let timing = timing.lock().map_err(|_| "timing unavailable")?;
    println!(
        "\nsemantic_retained_preview_worker_probe {}",
        serde_json::json!({
            "schema":1,"eligible":2,"covered":2,"unsearchable":0,"rank_slots":rank_slots,"scores":scores,
            "initial_ms":15000,"elapsed_ms":elapsed,"remaining_ms":15000-elapsed,
            "image_load_ms":timing.image_load,"image_ms":timing.image,
            "tokenizer_ms":timing.tokenizer,"text_load_ms":timing.text_load,"text_ms":timing.text,
            "preview_only":true,"original_availability_verified":false,"worker_joined":true,
        })
    );
    Ok(())
}

#[test]fn retained_result_thumbnail_preserves_aspect_and_never_enlarges(){let t=thumbnail([320,100],&vec![72;320*100*3]).unwrap();assert_eq!(t.size,[160,50]);assert_eq!(t.rgb.len(),160*50*3);assert!(t.rgb.iter().all(|&v|v==72));assert_eq!(thumbnail([2,1],&[1,2,3,4,5,6]).unwrap().rgb.as_ref(),&[1,2,3,4,5,6]);assert!(thumbnail([0,1],&[]).is_err());}
