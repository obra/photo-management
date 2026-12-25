//! The record of an import: which files were found, and what became of each. One file per import beside the library
//! (`ingests/<number>.jsonl`), a line for every folder that was finished, only ever added to. It is what a run that was
//! cut short goes on from, and what the report is made of, months later.
//!
//! What makes it safe to go on from: a folder's line is written after its photos were added, and it names the last of them
//! ([`FolderLine::last`]). The library and this file are separate files, so a crash can leave the line of a folder whose
//! photos never reached the disk. When a library is opened, the next number a photo of it would get is noted in every
//! unfinished record ([`Line::Opened`]): lines that name later photos are void, and those folders are gone through again.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::disk::Why;
use super::lanes::lock;

/// What an import was asked to do. The first line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Asked {
    pub version: u32,
    pub id: u32,
    /// When it was asked for; every photo it adds says it was added then.
    pub stamp: String,
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<u64>,
}

/// A file that was not added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub name: String,
    pub why: Why,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// A file with the same bytes as a photo the library has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOf {
    pub name: String,
    /// The path of the photo that is in the library.
    pub of: String,
}

fn zero(n: &u64) -> bool {
    *n == 0
}

/// One folder, gone through.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderLine {
    pub folder: String,
    /// Photos found: `added + here + refused`.
    pub files: u64,
    #[serde(skip_serializing_if = "zero")]
    pub added: u64,
    /// In the library already, the copies included.
    #[serde(skip_serializing_if = "zero")]
    pub here: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<CopyOf>,
    /// In the library already, and not the size or age they were then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
    #[serde(skip_serializing_if = "zero")]
    pub videos: u64,
    #[serde(skip_serializing_if = "zero")]
    pub sidecars: u64,
    #[serde(skip_serializing_if = "zero")]
    pub hidden: u64,
    #[serde(skip_serializing_if = "zero")]
    pub other: u64,
    /// Folders and files the import was told to stay out of.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// Some of the folder could not be listed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// The import stopped before all listed files were settled (not a listing failure).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// Tells this set of file names from another: a folder that has the same ones is not gone through again.
    pub names: String,
    /// The number of the last photo added (0: none).
    #[serde(skip_serializing_if = "zero")]
    pub last: u64,
}

impl FolderLine {
    /// Whether every photo found is accounted for.
    pub fn adds_up(&self) -> bool {
        self.files == self.added + self.here + self.refused.len() as u64
    }

    /// Whether it says anything worth a line.
    pub fn is_empty(&self) -> bool {
        self.files + self.videos + self.sidecars + self.hidden + self.other == 0 && self.left_out.is_empty() && !self.partial && !self.incomplete
    }
}

/// How an import stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Asked for, and another one is under way.
    #[default]
    Waiting,
    Running,
    Paused,
    Finished,
    /// It ended before everything was read: the app was closed, or a drive went away.
    Interrupted,
    Cancelled,
    /// Undone: what it added was removed again.
    Undone,
}

impl Status {
    /// Whether it can go on.
    pub fn is_open(self) -> bool {
        !matches!(self, Status::Finished | Status::Undone)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Line {
    Asked(Asked),
    RootMark {
        path: String,
        mark: String,
    },
    Folder(Box<FolderLine>),
    /// Files tried again (`names`), and what became of them this time.
    Again {
        names: Vec<String>,
        line: Box<FolderLine>,
    },
    Unreadable {
        folder: String,
        why: String,
    },
    /// The library was opened; a photo added now would get this number.
    Opened {
        next: u64,
    },
    Status {
        status: Status,
        at: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
        /// Every folder is walked again from here on.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        walk: bool,
    },
}

/// The numbers of an import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    /// Photos found: `added + here + refused`, and those still waiting.
    pub found: u64,
    pub added: u64,
    pub here: u64,
    /// Of those that were here: files elsewhere with the same bytes.
    pub copies: u64,
    /// Of those that were here: files that are not what they were when they were added.
    pub changed: u64,
    pub refused: u64,
    pub videos: u64,
    pub sidecars: u64,
    pub hidden: u64,
    pub other: u64,
    pub left_out: u64,
    pub folders: u64,
    pub unreadable_folders: u64,
}

impl Tally {
    /// Photos not read yet.
    pub fn waiting(&self) -> u64 {
        self.found.saturating_sub(self.added + self.here + self.refused)
    }

    fn count(&mut self, line: &FolderLine, by: fn(u64, u64) -> u64) {
        let parts = [
            (&mut self.found, line.files),
            (&mut self.added, line.added),
            (&mut self.here, line.here),
            (&mut self.copies, line.copies.len() as u64),
            (&mut self.changed, line.changed.len() as u64),
            (&mut self.refused, line.refused.len() as u64),
            (&mut self.videos, line.videos),
            (&mut self.sidecars, line.sidecars),
            (&mut self.hidden, line.hidden),
            (&mut self.other, line.other),
            (&mut self.left_out, line.left_out.len() as u64),
            (&mut self.folders, 1),
            (&mut self.unreadable_folders, u64::from(line.partial)),
        ];
        for (sum, n) in parts {
            *sum = by(*sum, n);
        }
    }

    pub fn add(&mut self, line: &FolderLine) {
        self.count(line, u64::saturating_add);
    }

    pub fn take(&mut self, line: &FolderLine) {
        self.count(line, u64::saturating_sub);
    }
}

/// Everything a record says, folded together.
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub asked: Asked,
    pub roots: BTreeMap<String, String>,
    pub folders: BTreeMap<String, FolderLine>,
    pub unreadable: BTreeMap<String, String>,
    pub status: Status,
    /// How it stood before that.
    pub before: Status,
    pub at: String,
    pub why: String,
}

impl Account {
    fn read(text: &str) -> Option<Account> {
        let mut out = Account::default();
        // (a line cut short by a crash is no line; what it said is found again)
        for line in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
            out.fold(line);
        }
        (out.asked.id > 0).then_some(out)
    }

    fn fold(&mut self, line: Line) {
        match line {
            Line::Asked(asked) => self.asked = asked,
            Line::RootMark { path, mark } => {
                self.roots.insert(path, mark);
            }
            Line::Folder(line) => self.put(*line),
            Line::Again { names, line } => {
                self.again(&names, *line);
            }
            Line::Unreadable { folder, why } => {
                self.unreadable.insert(folder, why);
            }
            Line::Opened { next } => self.folders.retain(|_, line| line.last < next),
            Line::Status { status, at, why, walk } => {
                self.before = std::mem::replace(&mut self.status, status);
                (self.at, self.why) = (at, why);
                if walk {
                    self.unreadable.clear();
                }
            }
        }
    }

    fn put(&mut self, line: FolderLine) {
        self.unreadable.remove(&line.folder);
        self.folders.insert(line.folder.clone(), line);
    }

    /// Take what became of the files `names`, tried on their own, into their folder's line. Returns the line as it was.
    fn again(&mut self, names: &[String], new: FolderLine) -> Option<FolderLine> {
        let before = self.folders.get(&new.folder).cloned();
        let line = self.folders.entry(new.folder.clone()).or_insert_with(|| FolderLine { folder: new.folder.clone(), ..Default::default() });
        let had = line.refused.len();
        let names: HashSet<&str> = names.iter().map(String::as_str).collect();
        line.refused.retain(|r| !names.contains(r.name.as_str()));
        let known = had.saturating_sub(line.refused.len()) as u64;
        line.files += new.files.saturating_sub(known);
        line.added += new.added;
        line.here += new.here;
        line.copies.extend(new.copies);
        line.changed.extend(new.changed);
        line.refused.extend(new.refused);
        line.last = line.last.max(new.last);
        before
    }

    pub fn tally(&self) -> Tally {
        let mut out = Tally { unreadable_folders: self.unreadable.len() as u64, ..Default::default() };
        self.folders.values().for_each(|line| out.add(line));
        out
    }

    /// The files that were refused, by folder.
    pub fn refused(&self) -> impl Iterator<Item = (&str, &Refused)> {
        self.folders.values().flat_map(|l| l.refused.iter().map(|r| (l.folder.as_str(), r)))
    }

    /// What `ingest.sessions` says of it.
    pub fn summary(&self) -> Value {
        let mut out = json!({
            "id": self.asked.id, "status": self.status, "started": self.asked.stamp, "ended": self.at, "paths": self.asked.paths,
            "canResume": self.status.is_open(),
        });
        if !self.why.is_empty() {
            out["why"] = json!(self.why);
        }
        merge(&mut out, json!(self.tally()));
        out
    }
}

pub(super) fn merge(into: &mut Value, more: Value) {
    if let (Some(into), Value::Object(more)) = (into.as_object_mut(), more) {
        into.extend(more);
    }
}

/// Where a record is kept: beside the library, or in memory for a library that is not on a disk.
#[derive(Clone, Debug)]
enum Place {
    File(PathBuf),
    Memory(Arc<Mutex<String>>),
}

/// The record of one import, being written.
#[derive(Clone, Debug)]
pub(super) struct Ledger {
    place: Place,
    pub account: Account,
}

impl Ledger {
    fn create(place: Place, asked: Asked, at: &str) -> io::Result<Ledger> {
        let mut out = Ledger { place, account: Account::default() };
        out.write(vec![
            Line::Asked(Asked { version: 2, ..asked }),
            Line::Status { status: Status::Waiting, at: at.into(), why: String::new(), walk: false },
        ])?;
        Ok(out)
    }

    /// Write `lines` and take them into the account. Written first: what is not on disk did not happen.
    fn write(&mut self, lines: Vec<Line>) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let mut text = String::new();
        for line in &lines {
            text.push_str(&serde_json::to_string(line)?);
            text.push('\n');
        }
        match &self.place {
            Place::Memory(kept) => lock(kept).push_str(&text),
            Place::File(path) => append(path, &text)?,
        }
        lines.into_iter().for_each(|l| self.account.fold(l));
        Ok(())
    }

    pub fn root_mark(&mut self, path: String, mark: String) -> io::Result<()> {
        self.write(vec![Line::RootMark { path, mark }])?;
        // This identity must survive loss of power before any later catalog writes.
        if let Place::File(path) = &self.place {
            std::fs::OpenOptions::new().write(true).open(path)?.sync_data()?;
        }
        Ok(())
    }

    pub fn invalidate_from(&mut self, first: u64) -> io::Result<()> {
        self.write(vec![Line::Opened { next: first }])
    }

    pub fn status(&mut self, status: Status, at: &str, why: &str, walk: bool) -> io::Result<()> {
        self.write(vec![Line::Status { status, at: at.into(), why: why.into(), walk }])
    }

    /// Write what became of whole folders, of files tried again (with their names), and which folders can't be listed.
    pub fn folders(&mut self, done: Vec<(FolderLine, Option<Vec<String>>)>, unreadable: Vec<(String, String)>) -> io::Result<()> {
        let done = done.into_iter().map(|(line, names)| match names {
            Some(names) => Line::Again { names, line: Box::new(line) },
            None => Line::Folder(Box::new(line)),
        });
        let lines = done.chain(unreadable.into_iter().map(|(folder, why)| Line::Unreadable { folder, why })).collect();
        self.write(lines)
    }
}

/// Add `text` to the file at `path`, on a line of its own even after a line that was cut short.
fn append(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).read(true).open(path)?;
    let mut last = *b"\n";
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    let text = if last == *b"\n" { text.to_owned() } else { format!("\n{text}") };
    file.write_all(text.as_bytes())
}

/// The records of a library's imports.
#[derive(Debug, Default, Clone)]
pub(super) struct Shelf {
    /// `None` for a library that is not on a disk.
    dir: Option<PathBuf>,
    memory: BTreeMap<u32, Arc<Mutex<String>>>,
}

impl Shelf {
    pub fn of(library: Option<&Path>) -> Shelf {
        Shelf { dir: library.map(|l| l.join(crate::library::INGESTS)), memory: BTreeMap::new() }
    }

    fn place(&mut self, id: u32) -> Place {
        match &self.dir {
            Some(dir) => Place::File(dir.join(format!("{id}.jsonl"))),
            None => Place::Memory(Arc::clone(self.memory.entry(id).or_default())),
        }
    }

    /// The numbers of the imports there is a record of, oldest first.
    pub fn ids(&self) -> Vec<u32> {
        let Some(dir) = &self.dir else { return self.memory.keys().copied().collect() };
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut out: Vec<u32> = entries.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".jsonl")?.parse().ok()).collect();
        out.sort_unstable();
        out
    }

    pub fn create(&mut self, asked: Asked, at: &str) -> io::Result<Ledger> {
        let place = self.place(asked.id);
        Ledger::create(place, asked, at)
    }

    /// The record of import `id`, as it stands.
    pub fn open(&self, id: u32) -> io::Result<Ledger> {
        let unknown = || io::Error::new(io::ErrorKind::NotFound, format!("there is no record of an import {id}"));
        let (place, text) = match &self.dir {
            Some(dir) => {
                let path = dir.join(format!("{id}.jsonl"));
                let bytes = std::fs::read(&path)?;
                (Place::File(path), String::from_utf8_lossy(&bytes).into_owned())
            }
            None => {
                let kept = Arc::clone(self.memory.get(&id).ok_or_else(unknown)?);
                let text = lock(&kept).clone();
                (Place::Memory(kept), text)
            }
        };
        Ok(Ledger { place, account: Account::read(&text).ok_or_else(unknown)? })
    }

    /// The library was just opened, and the next photo added to it gets the number `next`: say so in every record that is
    /// not finished, so that folders whose photos were lost in a crash are gone through again.
    pub fn opened(&self, next: u64) {
        let Some(dir) = &self.dir else { return };
        if !dir.is_dir() {
            return;
        }
        for id in self.ids() {
            let path = dir.join(format!("{id}.jsonl"));
            if last_status(&path).is_some_and(|s| !s.is_open()) {
                continue;
            }
            let line = serde_json::to_string(&Line::Opened { next }).unwrap_or_default();
            if let Err(e) = append(&path, &format!("{line}\n")) {
                log::warn!("the record of import {id} can't be written: {e}");
            }
        }
    }
}

/// The status a record ends with, read from its last lines alone; `None` when they are something else.
fn last_status(path: &Path) -> Option<Status> {
    const END: u64 = 4096;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(END))).ok()?;
    let mut bytes = Vec::new();
    file.take(END).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    match serde_json::from_str(text.lines().next_back()?).ok()? {
        Line::Status { status, .. } => Some(status),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(folder: &str, files: u64, last: u64) -> FolderLine {
        FolderLine { folder: folder.into(), files, added: files, last, ..Default::default() }
    }

    fn refused(name: &str) -> Refused {
        Refused { name: name.into(), why: Why::Unreadable, detail: String::new() }
    }

    fn shelf() -> (Shelf, Ledger) {
        let mut shelf = Shelf::default();
        let ledger = shelf.create(Asked { id: 3, paths: vec!["/a".into()], ..Default::default() }, "now").unwrap();
        (shelf, ledger)
    }

    /// Given a record cut anywhere in its text, when it is read, then what whole lines say still stands and it adds up.
    #[test]
    fn a_record_cut_short_still_reads() {
        let (shelf, mut ledger) = shelf();
        for n in 1..6u64 {
            ledger.folders(vec![(line(&format!("/a/{n}"), n, n * 10), None)], vec![]).unwrap();
        }
        let text = lock(&shelf.memory[&3]).clone();
        let mut most = 0;
        for cut in (0..=text.len()).filter(|c| text.is_char_boundary(*c)) {
            let Some(account) = Account::read(&text[..cut]) else { continue };
            assert!(account.folders.values().all(FolderLine::adds_up));
            assert!(account.folders.len() >= most, "a longer record says no less");
            most = account.folders.len();
        }
        assert_eq!(most, 5);
        assert_eq!(shelf.open(3).unwrap().account.tally(), ledger.account.tally());
    }

    /// Given folders whose photos were lost in a crash, when the library is opened again, then only their lines are void.
    #[test]
    fn folders_whose_photos_were_lost_are_void() {
        let (_, mut ledger) = shelf();
        ledger.folders(vec![(line("/a/kept", 2, 11), None), (line("/a/lost", 2, 13), None)], vec![]).unwrap();
        ledger.write(vec![Line::Opened { next: 13 }]).unwrap();
        assert_eq!(ledger.account.folders.keys().collect::<Vec<_>>(), ["/a/kept"]);
    }

    /// Given refused files tried again, when one is added and one refused once more, then nothing is counted twice.
    #[test]
    fn files_tried_again_keep_the_count() {
        let (_, mut ledger) = shelf();
        let first = FolderLine { files: 3, added: 1, refused: vec![refused("a"), refused("b")], ..line("/a", 0, 4) };
        ledger.folders(vec![(first, None)], vec![("/a/x".into(), "no".into())]).unwrap();
        let again = FolderLine { files: 2, added: 1, refused: vec![refused("b")], ..line("/a", 0, 9) };
        ledger.folders(vec![(again, Some(vec!["a".into(), "b".into()]))], vec![]).unwrap();
        let tally = ledger.account.tally();
        assert_eq!((tally.found, tally.added, tally.refused, tally.waiting()), (3, 2, 1, 0));
        assert_eq!(tally.unreadable_folders, 1);
        ledger.folders(vec![(line("/a/x", 1, 12), None)], vec![]).unwrap();
        assert_eq!(ledger.account.tally().unreadable_folders, 0, "a folder that could be listed is not unreadable any more");
    }
}
