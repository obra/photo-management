//! Derived measurements. A torn append is a cache miss, never a catalog operation.
use lightcraft_catalog::PhotoId;
use lightcraft_preview::Hash128;
use lightcraft_reads::{Source, Summary};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

const MAX_RECORD: usize = 64 * 1024;
const MAGIC: &[u8] = b"TSREAD04";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Faces {
    NotAnalyzed,
    Analyzed,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FaceBox {
    pub rect: [f32; 4],
    pub landmarks: [(f32, f32); 5],
    pub score: f32,
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub key: Hash128,
    pub source: Source,
    pub faces: Faces,
    pub boxes: Vec<FaceBox>,
    pub summary: Summary,
}

#[derive(Default)]
struct Index {
    entries: HashMap<PhotoId, Arc<Entry>>,
    forgotten: HashSet<PhotoId>,
    semantic_epoch: u64,
    semantic_exhausted: bool,
}

#[derive(Default)]
pub(crate) struct Store {
    index: RwLock<Index>,
    // The writer serializes changes, never held by lookups in the frame path.
    writer: Mutex<Option<File>>,
    on_disk: bool,
    gate: OnceLock<lightcraft_preview::WriteGate>,
    error: Mutex<Option<String>>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unrecognized reads record")
}

fn number<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = data.split_first_chunk::<N>()?;
    *data = rest;
    Some(*first)
}

fn encode(id: PhotoId, entry: Option<&Entry>) -> io::Result<Vec<u8>> {
    let mut out = id.0.to_le_bytes().to_vec();
    if let Some(e) = entry {
        out.push(1);
        out.extend(e.key.0.to_le_bytes());
        out.push(match e.source {
            Source::Unknown => 0,
            Source::Preview => 1,
            Source::File => 2,
            Source::Render => 3,
        });
        out.push(match e.faces {
            Faces::NotAnalyzed => 0,
            Faces::Analyzed => 1,
            Faces::Failed => 2,
        });
        e.summary.write(&mut out);
        let count = u16::try_from(e.boxes.len()).map_err(|_| invalid())?;
        if count > 255 {
            return Err(invalid());
        }
        out.extend(count.to_le_bytes());
        for f in &e.boxes {
            let values = f.rect.into_iter().chain(f.landmarks.into_iter().flat_map(|(x, y)| [x, y])).chain([f.score]);
            for x in values {
                if !x.is_finite() {
                    return Err(invalid());
                }
                out.extend(x.to_le_bytes());
            }
        }
    } else {
        out.push(0);
    }
    if out.len() > MAX_RECORD {
        return Err(invalid());
    }
    Ok(out)
}

fn decode(mut data: &[u8]) -> Option<(PhotoId, Option<Entry>)> {
    let id = PhotoId(u64::from_le_bytes(number(&mut data)?));
    let tag = number::<1>(&mut data)?[0];
    if tag == 0 && data.is_empty() {
        return Some((id, None));
    }
    if tag != 1 {
        return None;
    }
    let key = Hash128(u128::from_le_bytes(number(&mut data)?));
    let source = match number::<1>(&mut data)?[0] {
        0 => Source::Unknown,
        1 => Source::Preview,
        2 => Source::File,
        3 => Source::Render,
        _ => return None,
    };
    let faces = match number::<1>(&mut data)?[0] {
        0 => Faces::NotAnalyzed,
        1 => Faces::Analyzed,
        2 => Faces::Failed,
        _ => return None,
    };
    let summary = Summary::read(&mut data).ok()??;
    let count = u16::from_le_bytes(number(&mut data)?) as usize;
    if count > 255 || data.len() != count * 60 {
        return None;
    }
    let mut boxes = Vec::with_capacity(count);
    for _ in 0..count {
        let mut v = [0f32; 15];
        for x in &mut v {
            *x = f32::from_le_bytes(number(&mut data)?);
            if !x.is_finite() {
                return None;
            }
        }
        boxes.push(FaceBox { rect: v[..4].try_into().ok()?, landmarks: std::array::from_fn(|i| (v[4 + 2 * i], v[5 + 2 * i])), score: v[14] });
    }
    Some((id, Some(Entry { key, source, faces, boxes, summary })))
}

impl Index {
    fn apply(&mut self, id: PhotoId, entry: Option<Entry>) -> Option<Arc<Entry>> {
        if let Some(next) = self.semantic_epoch.checked_add(1) {
            self.semantic_epoch = next;
        } else {
            self.semantic_exhausted = true;
        }
        if let Some(entry) = entry {
            if !self.forgotten.contains(&id) {
                let receipt = Arc::new(entry);
                self.entries.insert(id, receipt.clone());
                return Some(receipt);
            }
        } else {
            self.entries.remove(&id);
            self.forgotten.insert(id);
        }
        None
    }
}

fn recover(file: &File) -> io::Result<(Index, u64)> {
    let mut read = BufReader::new(file);
    read.rewind()?;
    let mut magic = [0; 8];
    read.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(invalid());
    }
    let mut index = Index::default();
    let mut offset = 8;
    loop {
        let mut len = [0; 4];
        match read.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let len = u32::from_le_bytes(len) as usize;
        if !(9..=MAX_RECORD).contains(&len) {
            break;
        }
        let mut crc = [0; 4];
        if read.read_exact(&mut crc).is_err() {
            break;
        }
        let mut body = vec![0; len];
        match read.read_exact(&mut body) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        // A complete record of a different measurement version is ignored.
        if u32::from_le_bytes(crc) == crc32fast::hash(&body)
            && let Some((id, entry)) = decode(&body)
        {
            let _ = index.apply(id, entry);
        }
        offset += 8 + len as u64;
    }
    Ok((index, offset))
}

impl Store {
    pub fn unavailable(reason: String) -> Self {
        Self { on_disk: true, error: Mutex::new(Some(reason)), ..Self::default() }
    }
    pub fn open(dir: &Path, write: bool) -> io::Result<Self> {
        let path = dir.join("records");
        if write {
            std::fs::create_dir_all(dir)?;
        }
        let file = match OpenOptions::new().read(true).append(write).create(write).open(&path) {
            Ok(file) => file,
            Err(e) if !write && e.kind() == io::ErrorKind::NotFound => return Ok(Self { on_disk: true, ..Self::default() }),
            Err(e) => return Err(e),
        };
        if file.metadata()?.len() == 0 && write {
            (&file).write_all(MAGIC)?;
        }
        let (index, offset) = recover(&file)?;
        if write && offset < file.metadata()?.len() {
            file.set_len(offset)?;
        }
        Ok(Self {
            index: RwLock::new(index),
            writer: Mutex::new(write.then_some(file)),
            on_disk: true,
            gate: OnceLock::new(),
            error: Mutex::new(None),
        })
    }

    pub fn set_gate(&self, gate: lightcraft_preview::WriteGate) {
        let _ = self.gate.set(gate);
    }

    pub fn get(&self, id: PhotoId, key: Hash128) -> Option<Arc<Entry>> {
        self.index.read().unwrap_or_else(PoisonError::into_inner).entries.get(&id).filter(|e| e.key == key).cloned()
    }

    /// A conservative in-memory observation epoch; exact Entry arcs still
    /// establish individual receipts. Saturation refuses further observation.
    pub(crate) fn semantic_epoch(&self) -> Option<u64> {
        let index = self.index.read().unwrap_or_else(PoisonError::into_inner);
        (!index.semantic_exhausted && index.semantic_epoch < u64::MAX).then_some(index.semantic_epoch)
    }

    pub fn forgotten(&self, id: PhotoId) -> bool {
        self.index.read().unwrap_or_else(PoisonError::into_inner).forgotten.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.index.read().unwrap_or_else(PoisonError::into_inner).entries.len()
    }

    pub fn writable(&self) -> bool {
        !self.on_disk || self.writer.try_lock().map_or(true, |w| w.is_some())
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn put(&self, id: PhotoId, entry: Entry) -> io::Result<()> {
        self.put_with_receipt(id, entry).map(drop)
    }

    /// Successful insertion's exact Arc, not a second lookup after the writer
    /// has been released. Suppressed forgotten entries return None.
    pub(crate) fn put_with_receipt(&self, id: PhotoId, entry: Entry) -> io::Result<Option<Arc<Entry>>> {
        self.append(id, Some(entry))
    }

    pub fn forget(&self, id: PhotoId) -> io::Result<()> {
        self.append(id, None).map(drop)
    }

    fn append(&self, id: PhotoId, entry: Option<Entry>) -> io::Result<Option<Arc<Entry>>> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if self.forgotten(id) {
            return Ok(None);
        }
        if self.gate.get().is_some_and(|g| !g()) {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "reads folder is unavailable"));
        }
        if writer.is_none() && self.on_disk {
            if entry.is_some() {
                let _ = self.index.write().unwrap_or_else(PoisonError::into_inner).apply(id, entry);
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "measured in memory; readings store is not writable"));
            }
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "readings store is not writable"));
        }
        if let Some(file) = writer.as_mut() {
            let body = encode(id, entry.as_ref())?;
            let result = file
                .write_all(&(body.len() as u32).to_le_bytes())
                .and_then(|_| file.write_all(&crc32fast::hash(&body).to_le_bytes()))
                .and_then(|_| file.write_all(&body))
                .and_then(|_| if entry.is_none() { file.sync_data() } else { Ok(()) });
            if let Err(e) = result {
                *self.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.to_string());
                *writer = None;
                if entry.is_some() {
                    let _ = self.index.write().unwrap_or_else(PoisonError::into_inner).apply(id, entry);
                }
                return Err(e);
            }
        }
        Ok(self.index.write().unwrap_or_else(PoisonError::into_inner).apply(id, entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_writer_receipt_is_exact_and_forgotten_rows_never_return_one() {
        let store = Store::default();
        let id = PhotoId(7);
        let key = Hash128(9);
        let entry = Entry {
            key,
            source: Source::Unknown,
            faces: Faces::NotAnalyzed,
            boxes: vec![],
            summary: lightcraft_reads::measure(&lightcraft_reads::Input::default()).summary().clone(),
        };
        let first = store.put_with_receipt(id, entry.clone()).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &store.get(id, key).unwrap()));
        let epoch = store.semantic_epoch().unwrap();
        let second = store.put_with_receipt(id, entry.clone()).unwrap().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(store.semantic_epoch().unwrap() > epoch);
        store.forget(id).unwrap();
        assert!(store.put_with_receipt(id, entry.clone()).unwrap().is_none());
        assert!(store.get(id, key).is_none());
        store.index.write().unwrap().semantic_epoch = u64::MAX;
        assert!(store.semantic_epoch().is_none());
        store.put(PhotoId(8), entry).unwrap();
        assert!(store.semantic_epoch().is_none());
    }

    #[test]
    fn a_torn_tail_and_old_keys_do_not_lose_the_last_good_read() {
        let dir = std::env::temp_dir().join(format!("teststrip-reads-{}-{}", std::process::id(), lightcraft_preview::next_tick()));
        let store = Store::open(&dir, true).unwrap();
        let id = PhotoId(7);
        let key = Hash128(9);
        let summary = lightcraft_reads::measure(&lightcraft_reads::Input::default()).summary().clone();
        let entry = Entry {
            key,
            source: Source::Unknown,
            faces: Faces::Analyzed,
            boxes: vec![FaceBox { rect: [0.1, 0.2, 0.7, 0.8], landmarks: [(0.4, 0.4); 5], score: 0.8 }],
            summary,
        };
        store.put(id, entry.clone()).unwrap();
        drop(store);
        OpenOptions::new().append(true).open(dir.join("records")).unwrap().write_all(&[1, 2]).unwrap();
        let store = Store::open(&dir, true).unwrap();
        assert_eq!(store.get(id, key).unwrap().boxes[0].score, 0.8);
        assert!(store.get(id, Hash128(8)).is_none());
        store.forget(id).unwrap();
        store.put(id, entry).unwrap();
        drop(store);
        let store = Store::open(&dir, true).unwrap();
        assert!(store.forgotten(id) && store.get(id, key).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
