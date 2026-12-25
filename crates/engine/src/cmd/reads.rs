use super::{CommandSpec, cmd};
use crate::{Result, Session};
use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

fn id(p: &Value, command: &str) -> Result<PhotoId> {
    p.get("id").and_then(Value::as_u64).map(PhotoId).ok_or_else(|| super::bad(command, "an id is required"))
}
fn state(s: &mut Session, _: &Value) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    return Ok(s.survey_state());
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        Ok(json!({"active":false,"supported":false}))
    }
}
fn of(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id(p, "reads.of")?;
    #[cfg(not(target_arch = "wasm32"))]
    return Ok(s.survey_of(id));
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, id);
        Ok(json!({"status":"unsupported"}))
    }
}
fn stack(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id(p, "reads.stack")?;
    let frames =
        s.catalog.stop_of(id).map(|i| s.catalog.stops().frames(i).iter().copied().map(PhotoId).collect::<Vec<_>>()).unwrap_or_else(|| vec![id]);
    let verdict = s.survey_verdict(&frames);
    #[cfg(not(target_arch = "wasm32"))]
    let verdict = if p.get("wait").and_then(Value::as_bool).unwrap_or(false) {
        let mut verdict = verdict;
        let start = std::time::Instant::now();
        while s.survey_comparing() && start.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            verdict = s.survey_verdict(&frames);
        }
        verdict
    } else {
        verdict
    };
    Ok(json!({"ids":frames,"verdict":verdict,"comparing":s.survey_comparing(),"reason":lightcraft_reads::words::verdict(&verdict).to_string()}))
}
fn scan(s: &mut Session, p: &Value) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ids = p
            .get("ids")
            .map(|v| {
                v.as_array().ok_or_else(|| super::bad("reads.scan", "ids must be an array")).and_then(|a| {
                    a.iter().map(|v| v.as_u64().map(PhotoId).ok_or_else(|| super::bad("reads.scan", "invalid photo id"))).collect::<Result<Vec<_>>>()
                })
            })
            .transpose()?;
        s.survey_scan(ids, p.get("wait").and_then(Value::as_bool).unwrap_or(false))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(super::bad("reads.scan", "requires native files"))
    }
}
fn pause(s: &mut Session, p: &Value) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.survey_pause(p.get("on").or_else(|| p.get("pause")).and_then(Value::as_bool).unwrap_or(true));
        Ok(s.survey_state())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, p);
        Err(super::bad("reads.pause", "requires native files"))
    }
}
fn forget(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id(p, "reads.forget")?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.survey_forget(id)?;
        Ok(json!({"forgotten":id}))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, id);
        Err(super::bad("reads.forget", "requires native files"))
    }
}
fn pump(s: &mut Session, p: &Value) -> Result<Value> {
    Ok(json!({"active":s.survey_pump(p.get("pace").and_then(Value::as_str)==Some("pause"))}))
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "reads.state","Survey State",[],None,"{} → status and limits",super::always,state),
        cmd!(query "reads.of","Readings of Photo",[],None,"{id} → derived measurements and face status",super::always,of),
        cmd!(query "reads.stack","Readings of Stack",[],None,"{id,wait?:false} → ordered ids, status and conservative verdict",super::always,stack),
        cmd!("reads.scan", "Survey Photos", [], None, "{ids?,wait?:false} → schedule derived products", super::always, scan),
        cmd!("reads.pause", "Pause Survey", [], None, "{on?:true} → pause or resume", super::always, pause),
        cmd!("reads.forget", "Forget Readings", [], None, "{id} → forget derived readings, never an original", super::always, forget),
        cmd!(query "reads.pump","Pump Survey",[],None,"{pace?:pause|normal} → active",super::always,pump),
    ]
}
