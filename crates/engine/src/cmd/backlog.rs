//! The backlog commands use the same stop partition as the culling run.
use lightcraft_catalog::{Catalog, PhotoId};
use lightcraft_cull::backlog::{Backlog, By, Fact, Order, Wish};
use lightcraft_cull::run::Mark;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd};
use crate::{Result, Session, cull_run};

fn fact(catalog: &Catalog, albums: &std::collections::HashSet<PhotoId>, key: u64) -> Fact {
    let Some(p) = catalog.photo(PhotoId(key)) else { return Fact::default() };
    let bytes = catalog.companions(p.id).iter().filter_map(|id| catalog.photo(*id)).fold(p.file_size, |n, q| n.saturating_add(q.file_size));
    Fact {
        mark: cull_run::mark(catalog, key),
        bytes,
        worked_on: p.rating > 0 || p.label.is_some() || p.edited.is_some() || !p.meta.keywords.is_empty() || albums.contains(&p.id),
        named: p.meta.regions.iter().any(|r| r.name.as_ref().is_some_and(|name| !name.is_empty())),
    }
}
fn build(s: &Session, by: By) -> Backlog {
    let albums = s.catalog.albums().flat_map(|a| a.photos.iter().copied()).collect();
    Backlog::new(&s.catalog.stops(), by, &|key| fact(&s.catalog, &albums, key))
}
fn by(p: &Value) -> Result<By> {
    p.get("by").map_or(Ok(By::Shoot), |v| serde_json::from_value(v.clone()).map_err(|_| bad("backlog", "unknown grouping")))
}
fn order(p: &Value) -> Result<Order> {
    p.get("order").map_or(Ok(Order::default()), |v| serde_json::from_value(v.clone()).map_err(|_| bad("backlog", "unknown order")))
}
fn summary(s: &mut Session, p: &Value) -> Result<Value> {
    let backlog = build(s, by(p)?);
    Ok(json!({"total":backlog.total(),"undecided":backlog.total().undecided(),"time":s.cull_pace.left(&backlog.total().to_go)}))
}
fn shoots(s: &mut Session, p: &Value) -> Result<Value> {
    let backlog = build(s, by(p)?);
    let ranked = backlog.ranked(order(p)?);
    let rows: Vec<Value> = ranked.iter().filter_map(|r| Some(json!({"shoot":backlog.shoots().get(r.shoot as usize)?,"reasons":r.reasons}))).collect();
    Ok(json!({"shoots":rows,"total":backlog.total()}))
}
fn days(s: &mut Session, _: &Value) -> Result<Value> {
    // The same calendar tallies used by the source line; no second date algorithm.
    let days = s.catalog.calendar(&Default::default());
    Ok(
        json!({"days":days.iter().map(|d|json!({"day":d.day.map(|day|day.to_string()),"photos":d.photos,"undecided":d.undecided})).collect::<Vec<_>>()}),
    )
}
fn sitting(s: &mut Session, p: &Value) -> Result<Value> {
    let minutes = p
        .get("minutes")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| bad("backlog.sitting", "minutes must be positive"))?;
    let backlog = build(s, By::Shoot);
    let ranked = backlog.ranked(order(p)?);
    let stops = s.catalog.stops();
    let sitting =
        backlog.sitting(&stops, &|key| cull_run::mark(&s.catalog, key) == Mark::None, &ranked, &s.cull_pace, Wish { minutes, only_stacks: false });
    // A sitting's stops can be ranked by shoot; preserve that explicit order.
    let selected = stops.select(&sitting.stops);
    let name = format!("Cull for {minutes} minutes");
    let observed =
        p.get("observedOnly").map(|v| v.as_bool().ok_or_else(|| bad("backlog.sitting", "observedOnly must be true or false"))).transpose()?;
    s.start_cull_stops_observed(selected, name, format!("sitting:{minutes}"), true, observed)?;
    Ok(json!({"sitting":sitting,"run":s.cull_run.as_ref().map(|run|run.serial)}))
}
fn day(s: &mut Session, p: &Value) -> Result<Value> {
    let day = p
        .get("day")
        .and_then(Value::as_str)
        .filter(|day| day.len() == 10 && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok())
        .ok_or_else(|| bad("backlog.day", "supply a calendar day in YYYY-MM-DD form"))?;
    let filter = lightcraft_catalog::Filter { date: Some(day.to_owned()), ..Default::default() };
    let ids = s.catalog.query(&filter, &Default::default());
    if ids.is_empty() {
        return Err(bad("backlog.day", "no photos on that day"));
    }
    let observed = p.get("observedOnly").map(|v| v.as_bool().ok_or_else(|| bad("backlog.day", "observedOnly must be true or false"))).transpose()?;
    s.start_cull_observed(&ids, day.to_owned(), format!("backlog:day:{day}"), false, observed)?;
    Ok(json!({"run":s.cull_run.as_ref().map(|run|run.serial),"photos":ids.len()}))
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(read "backlog.summary","Backlog summary",[],None,"{by?}",always,summary),
        cmd!(read "backlog.shoots","Backlog shoots",[],None,"{by?,order?}",always,shoots),
        cmd!(read "backlog.days","Backlog calendar",[],None,"{}",always,days),
        cmd!(query "backlog.day","Cull photos of a day",[],None,"{day,observedOnly?:false}",always,day),
        cmd!(query "backlog.sitting","Start a sitting",[],None,"{minutes,order?,observedOnly?:false}",always,sitting),
    ]
}
