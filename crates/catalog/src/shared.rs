//! One develop settings value for all the photos whose settings are equal.
//!
//! A photo holds its settings behind an `Arc`, and so do its history steps, versions and import
//! look. Most photos of a library were never edited: without sharing, each holds a copy of the
//! same defaults (over a third of the memory an unedited JPEG's record takes), and so does every
//! raw with the same import look. Here every
//! settings value that enters a catalog, read from a saved library or given by a change, is
//! replaced by the one already held when an equal one is.
//! Settings whose masks refer to a snapshot's grid table are shared again once the references are
//! resolved (`resolve_grids` in `lib.rs`); settings without a reference are left as they were read.
//!
//! Sharing never lets one photo's edit reach another: settings behind an `Arc` are not changed
//! in place (the catalog replaces them; `Arc::make_mut` copies a value that is shared).
//!
//! **Equal means the same down to the JSON.** `==` takes -0.0 for 0.0, which the saved form, a
//! photo's fingerprint and the preview-cache key tell apart. Two values are shared only when
//! they are `==` and neither holds a negative zero. Settings holding a negative zero are left
//! alone: never shared, never what others share.
//!
//! What is held to compare with: the defaults, and on each thread the last few values seen (a
//! camera's import defaults, a photo's own history). The thread's list keeps nothing alive: a
//! value no photo holds any more is gone from it too.
//!
//! **Written once too** ([`Table`]): a segment of the saved library ([`crate::segments`]) and a log
//! record that holds the same settings twice write each value once, before the photo or the change that
//! holds it, and the places that hold it say which one. Photos that differ only in their white balance (every raw
//! has its own) share one entry and say their white balance beside it. What is empty or zero is
//! left out there as well. Everywhere else (a photo's fingerprint, XMP, the snapshot of a small
//! library) the JSON is what it always was: the table is only in use on the thread that writes or
//! reads such a record, while it does.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::sync::{Arc, OnceLock, Weak};

use lightcraft_develop::DevelopSettings;
use serde::de::{Deserialize, Deserializer};
use serde::ser::{Serialize, Serializer};

use crate::{HistoryStep, Photo, Version};

/// How many values a thread remembers besides the defaults and the current photo's.
const RECENT: usize = 4;

/// Whether a value holds a -0.0 anywhere (a float the saved JSON writes as `-0.0`): found by
/// walking it as `Serialize` does, so no text is built (writing every float out costs as much as
/// reading the library did).
fn has_negative_zero<T: serde::Serialize + ?Sized>(value: &T) -> bool {
    value.serialize(Walk { odd: Odd::NegativeZero, optional: false }).is_err()
}

/// Whether a value holds an infinite number or none (NaN) where one has to be. JSON has no such numbers: written as
/// `null`, the value can't be read again. (Of an optional number, `null` reads as "not known".)
pub(crate) fn has_no_number<T: serde::Serialize + ?Sized>(value: &T) -> bool {
    value.serialize(Walk { odd: Odd::NoNumber, optional: false }).is_err()
}

#[derive(Clone, Copy)]
enum Odd {
    NegativeZero,
    NoNumber,
}

/// Walks a value; stops with an error at the first odd number.
#[derive(Clone, Copy)]
struct Walk {
    odd: Odd,
    /// It is what an `Option` holds.
    optional: bool,
}

impl Walk {
    fn inside(self) -> Walk {
        Walk { optional: false, ..self }
    }

    fn number(self, v: f64) -> Walked {
        let odd = match self.odd {
            Odd::NegativeZero => v == 0.0 && v.is_sign_negative(),
            Odd::NoNumber => !v.is_finite() && !self.optional,
        };
        if odd { Err(Found) } else { Ok(()) }
    }
}

#[derive(Debug)]
struct Found;

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an odd number")
    }
}

impl std::error::Error for Found {}

impl serde::ser::Error for Found {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Found
    }
}

type Walked = Result<(), Found>;

macro_rules! nothing {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(fn $method(self, _: $ty) -> Walked { Ok(()) })*
    };
}

impl serde::Serializer for Walk {
    type Ok = ();
    type Error = Found;
    type SerializeSeq = Walk;
    type SerializeTuple = Walk;
    type SerializeTupleStruct = Walk;
    type SerializeTupleVariant = Walk;
    type SerializeMap = Walk;
    type SerializeStruct = Walk;
    type SerializeStructVariant = Walk;

    nothing!(serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32), serialize_i64(i64), serialize_i128(i128));
    nothing!(serialize_u8(u8), serialize_u16(u16), serialize_u32(u32), serialize_u64(u64), serialize_u128(u128));
    nothing!(serialize_char(char), serialize_str(&str), serialize_bytes(&[u8]), serialize_unit_struct(&'static str));

    fn serialize_f32(self, v: f32) -> Walked {
        self.number(v.into())
    }

    fn serialize_f64(self, v: f64) -> Walked {
        self.number(v)
    }

    fn serialize_none(self) -> Walked {
        Ok(())
    }

    fn serialize_some<T: serde::Serialize + ?Sized>(self, v: &T) -> Walked {
        v.serialize(Walk { optional: true, ..self })
    }

    fn serialize_unit(self) -> Walked {
        Ok(())
    }

    fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Walked {
        Ok(())
    }

    fn serialize_newtype_struct<T: serde::Serialize + ?Sized>(self, _: &'static str, v: &T) -> Walked {
        v.serialize(self.inside())
    }

    fn serialize_newtype_variant<T: serde::Serialize + ?Sized>(self, _: &'static str, _: u32, _: &'static str, v: &T) -> Walked {
        v.serialize(self.inside())
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_tuple(self, _: usize) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_tuple_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Walk, Found> {
        Ok(self.inside())
    }

    fn serialize_struct_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Walk, Found> {
        Ok(self.inside())
    }
}

macro_rules! walk_elements {
    ($($trait:ident::$method:ident),* $(,)?) => {
        $(impl serde::ser::$trait for Walk {
            type Ok = ();
            type Error = Found;

            fn $method<T: serde::Serialize + ?Sized>(&mut self, v: &T) -> Walked {
                v.serialize(self.inside())
            }

            fn end(self) -> Walked {
                Ok(())
            }
        })*
    };
}

walk_elements!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

impl serde::ser::SerializeMap for Walk {
    type Ok = ();
    type Error = Found;

    fn serialize_key<T: serde::Serialize + ?Sized>(&mut self, k: &T) -> Walked {
        k.serialize(self.inside())
    }

    fn serialize_value<T: serde::Serialize + ?Sized>(&mut self, v: &T) -> Walked {
        v.serialize(self.inside())
    }

    fn end(self) -> Walked {
        Ok(())
    }
}

impl serde::ser::SerializeStruct for Walk {
    type Ok = ();
    type Error = Found;

    fn serialize_field<T: serde::Serialize + ?Sized>(&mut self, _: &'static str, v: &T) -> Walked {
        v.serialize(self.inside())
    }

    fn end(self) -> Walked {
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for Walk {
    type Ok = ();
    type Error = Found;

    fn serialize_field<T: serde::Serialize + ?Sized>(&mut self, _: &'static str, v: &T) -> Walked {
        v.serialize(self.inside())
    }

    fn end(self) -> Walked {
        Ok(())
    }
}

fn held_default() -> &'static Arc<DevelopSettings> {
    static DEFAULT: OnceLock<Arc<DevelopSettings>> = OnceLock::new();
    DEFAULT.get_or_init(|| Arc::new(DevelopSettings::default()))
}

/// The default settings, held once.
pub fn default_settings() -> Arc<DevelopSettings> {
    held_default().clone()
}

/// What a thread has seen: pointers that keep nothing alive (a value the catalog let go of is
/// gone from here too). None of the values holds a negative zero.
#[derive(Default)]
struct Seen {
    /// The settings of the photo being read or added: its history (up to 200 steps, each seen
    /// after it) usually ends with them.
    current: Option<Weak<DevelopSettings>>,
    /// The last few values, the latest first.
    recent: Vec<Weak<DevelopSettings>>,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::new(Seen::default());
}

/// How many values this thread remembers now (tests).
#[cfg(test)]
pub(crate) fn remembered() -> usize {
    SEEN.with(|seen| seen.borrow().recent.len())
}

/// `settings`, or the value already held that is the same.
pub fn settings(settings: Arc<DevelopSettings>) -> Arc<DevelopSettings> {
    share(settings, false)
}

/// [`settings`] for a photo's own settings (`current`): what its history is compared with first.
fn share(settings: Arc<DevelopSettings>, current: bool) -> Arc<DevelopSettings> {
    // (looked for at most once, and only when an equal value turned up or this one is kept)
    let exact = OnceCell::new();
    let exact = || *exact.get_or_init(|| !has_negative_zero(settings.as_ref()));
    let same = |held: &Arc<DevelopSettings>| Arc::ptr_eq(held, &settings) || (**held == *settings && exact());
    let default = held_default();
    if same(default) {
        // (the held default is compared with anyway)
        if current {
            let _ = SEEN.try_with(|seen| seen.try_borrow_mut().map(|mut s| s.current = None));
        }
        return default.clone();
    }
    let found = SEEN.try_with(|seen| {
        let mut seen = seen.try_borrow_mut().ok()?;
        let found = seen.current.as_ref().and_then(Weak::upgrade).filter(|s| same(s)).or_else(|| {
            // (values that are gone drop out as they are met)
            let mut found = None;
            seen.recent.retain(|w| match w.upgrade() {
                Some(s) if found.is_none() && same(&s) => {
                    found = Some(s);
                    false
                }
                Some(_) => true,
                None => false,
            });
            if let Some(f) = &found {
                seen.recent.insert(0, Arc::downgrade(f));
            }
            found
        });
        if found.is_none() && exact() {
            seen.recent.truncate(RECENT - 1);
            seen.recent.insert(0, Arc::downgrade(&settings));
        }
        if current {
            seen.current = match &found {
                Some(f) => Some(Arc::downgrade(f)),
                None => exact().then(|| Arc::downgrade(&settings)),
            };
        }
        found
    });
    // (a thread shutting down: as it came)
    found.ok().flatten().unwrap_or(settings)
}

/// Share the settings of a history step.
pub(crate) fn step(step: &mut HistoryStep) {
    step.settings = settings(step.settings.clone());
}

/// What a change's settings are compared with first: the photo's own settings.
pub(crate) struct Anchor {
    own: Arc<DevelopSettings>,
    /// Whether `own` holds no negative zero (looked for once, and only when an equal value turned up).
    exact: OnceCell<bool>,
}

impl Anchor {
    pub(crate) fn new(own: Arc<DevelopSettings>) -> Self {
        Self { own, exact: OnceCell::new() }
    }

    /// `s`, or the photo's own settings when equal (and neither holds a negative zero), or else what [`settings`] says.
    fn settings(&self, s: Arc<DevelopSettings>) -> Arc<DevelopSettings> {
        if Arc::ptr_eq(&self.own, &s) {
            return s;
        }
        if *self.own == *s && *self.exact.get_or_init(|| !has_negative_zero(self.own.as_ref())) && !has_negative_zero(s.as_ref()) {
            return self.own.clone();
        }
        settings(s)
    }

    pub(crate) fn step(&self, step: &mut HistoryStep) {
        step.settings = self.settings(step.settings.clone());
    }

    pub(crate) fn versions(&self, versions: &mut [Version]) {
        for v in versions {
            v.settings = self.settings(v.settings.clone());
        }
    }
}

/// Share the settings of versions.
pub(crate) fn versions(versions: &mut [Version]) {
    for v in versions {
        v.settings = settings(v.settings.clone());
    }
}

/// Share every settings value a photo holds.
pub(crate) fn photo(p: &mut Photo) {
    p.develop = share(p.develop.clone(), true);
    p.history.iter_mut().for_each(step);
    versions(&mut p.versions);
    p.import_look = p.import_look.take().map(settings);
}

/// Where a settings value is in a [`Table`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    entry: u32,
    /// Its white balance (temperature, tint), when that isn't the entry's.
    wb: Option<(f64, f64)>,
}

/// An entry of a [`Table`]: its number, and its white balance.
type Entry = (u32, (f64, f64));

/// Settings values and their masks' grids, each written once, and where they are.
#[derive(Default)]
pub(crate) struct Table {
    grids: HashMap<Arc<str>, u32>,
    /// By what they say but for their white balance ([`Table::digest`]): each entry's number, and its white balance.
    entries: HashMap<(u64, u64), Entry>,
    /// The entry of the value that was added last, without its white balance: what most of a preset given to many photos
    /// is found by, as a comparison takes far less than their JSON. (One that holds a negative zero isn't kept here.)
    last: Option<(DevelopSettings, Entry)>,
    hashes: (RandomState, RandomState),
    /// Where the value at each address is.
    places: HashMap<*const DevelopSettings, Place>,
}

/// Something new in a table, as JSON.
pub(crate) enum Part<'a> {
    Grid(&'a str),
    Settings(&'a str),
}

impl Table {
    /// Give `s` its place. `out` is handed what the table didn't have yet: the settings, after the grids they refer to.
    /// `s` must stay where it is while the table is in use, as a place goes by address.
    pub(crate) fn add(&mut self, s: &Arc<DevelopSettings>, out: &mut dyn FnMut(Part<'_>) -> io::Result<()>) -> io::Result<()> {
        if self.places.contains_key(&Arc::as_ptr(s)) {
            return Ok(());
        }
        let (mut own, mut new) = (HashMap::new(), Vec::new());
        s.visit_seg_masks(&mut |m| {
            if !m.data.is_empty() {
                let next = self.grids.len() as u32;
                let i = *self.grids.entry(m.data.clone()).or_insert_with(|| {
                    new.push(m.data.clone());
                    next
                });
                own.insert(m.data.to_string(), i);
            }
        });
        new.iter().try_for_each(|grid| out(Part::Grid(&serde_json::to_string(grid)?)))?;
        let wb = (s.wb.temp, s.wb.tint);
        let mut rest = DevelopSettings::clone(s);
        (rest.wb.temp, rest.wb.tint) = (0.0, 0.0);
        let last = self.last.as_ref().filter(|(last, _)| *last == rest && !has_negative_zero(&rest)).map(|(_, entry)| *entry);
        let (entry, its) = match last {
            Some(last) => last,
            None => {
                let entry = lightcraft_develop::with_grid_interner(own, || self.entry_of(s, &rest, out))
                    .unwrap_or_else(|| Err(io::Error::other("a settings table inside a snapshot")))?;
                self.last = (!has_negative_zero(&rest)).then_some((rest, entry));
                entry
            }
        };
        let same = its.0.to_bits() == wb.0.to_bits() && its.1.to_bits() == wb.1.to_bits();
        let place = Place { entry, wb: (!same).then_some(wb) };
        self.places.insert(Arc::as_ptr(s), place);
        Ok(())
    }

    /// The entry of `s`, a new one where there is none yet. `rest`: `s` without its white balance.
    fn entry_of(&mut self, s: &DevelopSettings, rest: &DevelopSettings, out: &mut dyn FnMut(Part<'_>) -> io::Result<()>) -> io::Result<Entry> {
        let digest = self.digest(&serde_json::to_string(rest)?);
        if let Some(known) = self.entries.get(&digest) {
            return Ok(*known);
        }
        out(Part::Settings(&serde_json::to_string(s)?))?;
        let entry = (self.entries.len() as u32, (s.wb.temp, s.wb.tint));
        self.entries.insert(digest, entry);
        Ok(entry)
    }

    /// 128 bits that stand for `text`, which isn't kept: the settings of a long history would take more memory than the
    /// photos do.
    fn digest(&self, text: &str) -> (u64, u64) {
        (self.hashes.0.hash_one(text), self.hashes.1.hash_one(text))
    }

    /// Write with `f`, the settings on this thread as their places in the table.
    pub(crate) fn write<T>(&mut self, f: impl FnOnce() -> T) -> T {
        struct Lent<'a>(&'a mut Table, Option<HashMap<*const DevelopSettings, Place>>);
        impl Drop for Lent<'_> {
            fn drop(&mut self) {
                self.0.places = WRITING.with(|w| w.replace(self.1.take())).unwrap_or_default();
            }
        }
        let places = std::mem::take(&mut self.places);
        let _lent = Lent(self, WRITING.with(|w| w.replace(Some(places))));
        f()
    }
}

thread_local! {
    static WRITING: RefCell<Option<HashMap<*const DevelopSettings, Place>>> = const { RefCell::new(None) };
    static READING: RefCell<Option<Vec<Arc<DevelopSettings>>>> = const { RefCell::new(None) };
    static COUNTING: RefCell<Option<Arc<crate::segments::LoadProgress>>> = const { RefCell::new(None) };
}

type Slot<T> = std::thread::LocalKey<RefCell<Option<T>>>;

/// Run `f` with `value` in `slot`, and put back what was there.
fn within<V: 'static, T>(slot: &'static Slot<V>, value: V, f: impl FnOnce() -> T) -> T {
    struct Restore<V: 'static>(&'static Slot<V>, Option<V>);
    impl<V: 'static> Drop for Restore<V> {
        fn drop(&mut self) {
            let _ = self.0.try_with(|s| s.replace(self.1.take()));
        }
    }
    let _restore = Restore(slot, slot.with(|s| s.replace(Some(value))));
    f()
}

/// Read with `f`, places in the settings table `table` on this thread as the settings they stand for.
pub(crate) fn reading<T>(table: Vec<Arc<DevelopSettings>>, f: impl FnOnce() -> T) -> T {
    within(&READING, table, f)
}

/// Read with `f`, counting the photos read on this thread in `progress`.
pub(crate) fn counting<T>(progress: Arc<crate::segments::LoadProgress>, f: impl FnOnce() -> T) -> T {
    within(&COUNTING, progress, f)
}

/// Settings of a table as they were read, equal ones shared, with the grids their masks refer to.
pub(crate) fn entry(grids: &[Arc<str>], mut s: DevelopSettings) -> Result<Arc<DevelopSettings>, String> {
    let mut dangling = false;
    s.visit_seg_masks_mut(&mut |m| {
        if let Some(i) = m.grid.take() {
            match grids.get(i as usize) {
                Some(data) => m.data = data.clone(),
                None => dangling = true,
            }
        }
    });
    if dangling { Err("a mask refers to a grid that isn't there".into()) } else { Ok(settings(Arc::new(s))) }
}

/// One more entry of the table in use ([`reading`]).
pub(crate) fn learn(entry: Arc<DevelopSettings>) {
    READING.with(|r| r.borrow_mut().iter_mut().for_each(|table| table.push(entry.clone())));
}

/// Whether to leave `v` out (`skip_serializing_if`): it is what reading makes of a missing field, in a record with a
/// settings table. Elsewhere it is written, as it always was.
pub(crate) fn blank<T: Default + PartialEq>(v: &T) -> bool {
    WRITING.with(|w| w.borrow().is_some()) && *v == T::default()
}

/// Settings as a saved library holds them (`serialize_with`): in full, or a place in the record's table.
pub(crate) fn serialize<S: Serializer>(settings: &Arc<DevelopSettings>, s: S) -> Result<S::Ok, S::Error> {
    match WRITING.with(|w| w.borrow().as_ref().and_then(|t| t.get(&Arc::as_ptr(settings)).copied())) {
        Some(Place { entry, wb: None }) => s.serialize_u32(entry),
        Some(Place { entry, wb: Some((temp, tint)) }) => (entry, temp, tint).serialize(s),
        None => DevelopSettings::serialize(settings, s),
    }
}

/// [`serialize`] for settings a photo may not have (its import look).
pub(crate) fn serialize_optional<S: Serializer>(settings: &Option<Arc<DevelopSettings>>, s: S) -> Result<S::Ok, S::Error> {
    match settings {
        Some(settings) => serialize(settings, s),
        None => s.serialize_none(),
    }
}

/// Settings where a table is in use: a place in it, or in full.
struct Held;

impl<'de> serde::de::Visitor<'de> for Held {
    type Value = Arc<DevelopSettings>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("develop settings, or their place in the settings table")
    }

    fn visit_u64<E: serde::de::Error>(self, entry: u64) -> Result<Self::Value, E> {
        at(entry).ok_or_else(|| E::custom(format!("settings {entry} aren't in the table")))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        use serde::de::Error;
        let (Some(entry), Some(temp), Some(tint)) = (seq.next_element::<u64>()?, seq.next_element::<f64>()?, seq.next_element::<f64>()?) else {
            return Err(A::Error::custom("a white balance is a temperature and a tint"));
        };
        let mut s = DevelopSettings::clone(&*self.visit_u64::<A::Error>(entry)?);
        (s.wb.temp, s.wb.tint) = (temp, tint);
        Ok(Arc::new(s))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        DevelopSettings::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Arc::new)
    }
}

/// Entry `i` of the table in use.
fn at(i: u64) -> Option<Arc<DevelopSettings>> {
    READING.with(|r| r.borrow().as_ref()?.get(usize::try_from(i).ok()?).cloned())
}

/// The settings that come next, whether or not a table is in use.
fn held<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<DevelopSettings>, D::Error> {
    if READING.with(|r| r.borrow().is_some()) { d.deserialize_any(Held) } else { DevelopSettings::deserialize(d).map(Arc::new) }
}

/// Settings read from a saved library (`deserialize_with`): shared.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<DevelopSettings>, D::Error> {
    held(d).map(|s| share(s, false))
}

/// [`deserialize`] for a photo's own settings: what its history, read after them, is compared
/// with first.
pub(crate) fn deserialize_current<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<DevelopSettings>, D::Error> {
    COUNTING.with(|c| {
        if let Some(progress) = c.borrow().as_ref() {
            progress.add(1);
        }
    });
    held(d).map(|s| share(s, true))
}

/// [`deserialize`] for settings a photo may not have (its import look).
pub(crate) fn deserialize_optional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Arc<DevelopSettings>>, D::Error> {
    d.deserialize_option(HeldOrNot)
}

struct HeldOrNot;

impl<'de> serde::de::Visitor<'de> for HeldOrNot {
    type Value = Option<Arc<DevelopSettings>>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("develop settings or null")
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        deserialize(d).map(Some)
    }
}
