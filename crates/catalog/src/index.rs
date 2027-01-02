//! Lookups derived from the catalog's own data, so questions asked once per photo of a big library
//! don't scan a list each time: whether a regular album holds a photo, which photos have their file in
//! a folder, which have a file of a given name, which photos have the same content, and the text a
//! smart album's Text rule reads (made for every photo the first time a rule asks for it). What is
//! asked of every photo at once is in [`crate::columns`].
//!
//! They are never saved (the on-disk format is unchanged). Each is built on first use from what
//! the catalog holds, so a catalog read from a snapshot, replayed from the journal or cloned starts
//! without them and builds them when asked. Once built, [`crate::Catalog::apply`] keeps them up to
//! date: the ops that change album photos (`AddAlbum`, `RemoveAlbum`, `SetAlbumPhotos`) and those that add, remove or point a photo at
//! another file (`AddPhoto`, `RemovePhoto`, `Relink`, `SetFile`) update them as they apply,
//! inverses and the rollback of a failed batch included, as those are ops too. An op that can
//! change a photo's keywords forgets the keyword index; the next ask builds it anew (from the columns, in a few
//! milliseconds). The contents index
//! is kept up to date, and the photos with a photo's content touched, by the ops that change a
//! photo's content as the library sees it, once a rule has built it or while a smart album asks
//! about contents ([`Catalog::follows_contents`], [`Catalog::content_moved`]).
//! The Text rules' text follows every op that changes a photo's fields, and the photo moving to another place in memory.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
#[cfg(unix)]
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::columns::{push_lowercase, tag};
use crate::{AlbumId, Catalog, Photo, PhotoId, Source, StackId};

#[derive(Default)]
pub(crate) struct Indexes {
    /// Album → its photos (regular albums; a smart album's list is empty).
    albums: OnceLock<HashMap<AlbumId, HashSet<PhotoId>>>,
    /// Content ([`content_key`]) → the photos that have it.
    contents: OnceLock<HashMap<String, Vec<PhotoId>>>,
    /// Whether a smart album asks whether a photo has the same content as another ([`Catalog::follows_contents`]).
    contents_asked: OnceLock<bool>,
    /// Folder (its [`photo_folder_index_key`], lower-cased) → the photos whose file is directly in
    /// it, whatever their state (in the library, in Recently Deleted, browsed in Local). Demo
    /// photos have none.
    folders: OnceLock<HashMap<String, HashSet<PhotoId>>>,
    /// File name, lower-cased ([`file_name_index_key`]) → the photos whose file has it (same
    /// states as `folders`).
    names: OnceLock<HashMap<String, HashSet<PhotoId>>>,
    /// Path-only source custody, including missing, deleted, Local and virtual File rows.
    #[cfg(unix)]
    source_admission: OnceLock<SourceAdmissionPaths>,
    /// Sidecar stem key, matching the engine's naming policy.
    stems: OnceLock<HashMap<String, Vec<PhotoId>>>,
    /// The library's keywords, and the photos that have them.
    keywords: OnceLock<KeywordIndex>,
    /// Deepest listed keyword with synonyms. Zero avoids any work per photo
    /// on the common path where the library has no aliases.
    synonym_depth: OnceLock<usize>,
    /// The smart albums on a loop (see [`crate::Catalog::album_on_a_loop`]). Built from the albums'
    /// rules, so forgotten whenever an album is added or removed or its rules change (and by no
    /// other op: photos never change which album tests which).
    looping: OnceLock<BTreeSet<AlbumId>>,
    /// Photo → the lower-cased text a smart album's Text rule looks through ([`crate::rules::rule_text`]).
    rule_text: OnceLock<ByPhoto<RuleText>>,
}

/// A copy builds its own when asked (copies are made to be saved, not queried).
impl Clone for Indexes {
    fn clone(&self) -> Self {
        Indexes::default()
    }
}

/// Derived from the rest of the catalog: two catalogs with the same data are equal whatever was
/// built.
impl PartialEq for Indexes {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Indexes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keywords = self.keywords.get().map(|i| i.counts().count());
        f.debug_struct("Indexes")
            .field("albums", &self.albums.get().map(HashMap::len))
            .field("folders", &self.folders.get().map(HashMap::len))
            .field("names", &self.names.get().map(HashMap::len))
            .field("stems", &self.stems.get().map(HashMap::len))
            .field("keywords", &keywords)
            .finish()
    }
}

impl Indexes {
    /// An op is about to add or remove an album or change its rules (the undo of any of them is
    /// one of those too): the albums on a loop are worked out again when asked.
    pub(crate) fn forget_loops(&mut self) {
        self.looping.take();
    }

    /// Album `id` holds `photos` now (`None`: it is gone).
    pub(crate) fn album_changed(&mut self, id: AlbumId, photos: Option<&[PhotoId]>) {
        let Some(m) = self.albums.get_mut() else { return };
        match photos {
            Some(photos) => {
                m.insert(id, photos.iter().copied().collect());
            }
            None => {
                m.remove(&id);
            }
        }
    }

    /// Photo `id` is `p` now (`None`: it is gone): the text kept for it is made again.
    pub(crate) fn text_changed(&mut self, id: PhotoId, p: Option<&Photo>) {
        if let Some(m) = self.rule_text.get_mut() {
            match p {
                Some(p) => m.insert(id, RuleText::of(p)),
                None => m.remove(&id),
            };
        }
    }

    /// Photo `id` is about to be changed in place, at `p`: an edit of a photo that others hold
    /// (`Arc::make_mut`) puts it at another address, which its text follows.
    pub(crate) fn text_moved(&mut self, id: PhotoId, p: &Photo) {
        let at = addr(p);
        if let Some(t) = self.rule_text.get_mut().and_then(|m| m.get_mut(&id)) {
            t.at = at;
        }
    }

    /// Photo `id` had content `old` and has `new` now (`None`: none the library counts).
    fn content_changed(&mut self, id: PhotoId, old: Option<&str>, new: Option<String>) {
        let Some(m) = self.contents.get_mut() else { return };
        if let Some(old) = old
            && let Some(ids) = m.get_mut(old)
        {
            ids.retain(|p| *p != id);
            if ids.is_empty() {
                m.remove(old);
            }
        }
        if let Some(new) = new {
            m.entry(new).or_default().push(id);
        }
    }

    /// An album came, went or got other rules: whether a smart album asks about contents is asked again.
    pub(crate) fn albums_changed(&mut self) {
        self.contents_asked = OnceLock::new();
    }

    /// Photo `id`'s file was at `old` and is at `new` now (`None`: no file, or the photo was added
    /// or is gone).
    pub(crate) fn file_changed(&mut self, id: PhotoId, old: Option<&str>, new: Option<&str>) {
        if old == new {
            return;
        }
        if let Some(m) = self.folders.get_mut() {
            rekey(m, id, old.and_then(photo_folder_index_key), new.and_then(photo_folder_index_key));
        }
        if let Some(m) = self.names.get_mut() {
            rekey(m, id, old.and_then(file_name_index_key), new.and_then(file_name_index_key));
        }
        #[cfg(unix)]
        if let Some(index) = self.source_admission.get_mut() {
            if let Some(path) = old {
                index.remove(id, path);
            }
            if let Some(path) = new {
                index.insert(id, path);
            }
        }
        if let Some(index) = self.stems.get_mut() {
            if let Some(key) = old.map(sidecar_stem_key)
                && let Some(ids) = index.get_mut(&key)
            {
                ids.retain(|p| *p != id);
                if ids.is_empty() {
                    index.remove(&key);
                }
            }
            if let Some(key) = new.map(sidecar_stem_key) {
                index.entry(key).or_default().push(id);
            }
        }
    }

    /// The library's keywords changed: the index is forgotten and the next ask builds it anew.
    pub(crate) fn keywords_changed(&mut self) {
        self.keywords.take();
        self.synonym_depth.take();
    }

    /// Whether the keyword index is built (not forgotten since it last was).
    #[cfg(test)]
    pub(crate) fn keywords_built(&self) -> bool {
        self.keywords.get().is_some()
    }
}

/// The catalog spelling of a source, without asking the filesystem to identify it.
pub fn source_path_key(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        PathBuf::from(crate::query::folder_key(&path.to_string_lossy()))
    }
    #[cfg(not(windows))]
    {
        // No symlink resolution: collapse only the recorded lexical spelling.
        // This intentionally treats a potentially ambiguous parent traversal conservatively.
        use std::path::Component;
        let mut key = PathBuf::new();
        for part in path.components() {
            match part {
                Component::ParentDir if key.components().next_back().is_some_and(|p| matches!(p, Component::Normal(_))) => {
                    key.pop();
                }
                Component::ParentDir if key.has_root() => {}
                _ => key.push(part.as_os_str()),
            }
        }
        // macOS commonly uses case-insensitive volumes; refuse known
        // differing-case records conservatively even on case-sensitive Mac disks.
        // This does not claim every filesystem's Unicode equivalence.
        if cfg!(target_os = "macos") { PathBuf::from(key.to_string_lossy().to_lowercase()) } else { key }
    }
}

/// The folder `path` is in (`.` for a bare file name).
pub fn source_parent(path: &Path) -> &Path {
    path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// Derived pathname facts for owner-side source admission, not physical file identity.
/// All keys retain the existing cross-platform basename gate. Absolute lexical keys
/// and raw physical parent spellings are separate: resolving `..` lexically must
/// not alter the path passed to filesystem metadata. Relative records are checked
/// against the current cwd by the caller rather than cached as absolute keys.
#[cfg(unix)]
#[derive(Default)]
pub struct SourceAdmissionPaths {
    lexical: BTreeMap<String, BTreeMap<PathBuf, Vec<PhotoId>>>,
    relative: BTreeMap<String, Vec<PhotoId>>,
    parents: BTreeMap<OsString, BTreeMap<String, Vec<PhotoId>>>,
    by_name: BTreeMap<String, BTreeSet<OsString>>,
}

#[cfg(unix)]
fn remove_admission_id<K: Ord + std::borrow::Borrow<Q>, Q: Ord + ?Sized>(map: &mut BTreeMap<K, Vec<PhotoId>>, key: &Q, id: PhotoId) -> bool {
    let Some(ids) = map.get_mut(key) else { return false };
    ids.retain(|p| *p != id);
    if ids.is_empty() {
        map.remove(key);
        true
    } else {
        false
    }
}

#[cfg(unix)]
impl SourceAdmissionPaths {
    fn insert(&mut self, id: PhotoId, path: &str) {
        let Some(name) = file_name_index_key(path) else { return };
        let raw = Path::new(path);
        if !raw.is_absolute() {
            self.relative.entry(name).or_default().push(id);
            return;
        }
        self.lexical.entry(name.clone()).or_default().entry(source_path_key(raw)).or_default().push(id);
        let parent = source_parent(raw).as_os_str().to_os_string();
        let ids = self.parents.entry(parent.clone()).or_default().entry(name.clone()).or_default();
        if ids.is_empty() {
            self.by_name.entry(name).or_default().insert(parent);
        }
        ids.push(id);
    }

    fn remove(&mut self, id: PhotoId, path: &str) {
        let Some(name) = file_name_index_key(path) else { return };
        let raw = Path::new(path);
        if !raw.is_absolute() {
            remove_admission_id(&mut self.relative, &name, id);
            return;
        }
        if let Some(paths) = self.lexical.get_mut(&name) {
            remove_admission_id(paths, &source_path_key(raw), id);
            if paths.is_empty() {
                self.lexical.remove(&name);
            }
        }
        self.remove_parent(id, &name, source_parent(raw).as_os_str());
    }

    fn remove_parent(&mut self, id: PhotoId, name: &str, parent: &OsStr) {
        let Some(names) = self.parents.get_mut(parent) else { return };
        let removed_last = remove_admission_id(names, name, id);
        if names.is_empty() {
            self.parents.remove(parent);
        }
        if removed_last && let Some(parents) = self.by_name.get_mut(name) {
            parents.remove(parent);
            if parents.is_empty() {
                self.by_name.remove(name);
            }
        }
    }

    /// Absolute normalized pathname matches in the original basename bucket.
    pub fn lexical_ids(&self, name: &str, key: &Path) -> &[PhotoId] {
        self.lexical.get(name).and_then(|paths| paths.get(key)).map_or(&[], Vec::as_slice)
    }

    /// Relative spelling candidates, resolved afresh by the caller.
    pub fn relative_ids(&self, name: &str) -> &[PhotoId] {
        self.relative.get(name).map_or(&[], Vec::as_slice)
    }

    /// The raw native parent paths containing this basename, irrespective of availability.
    pub fn parents_for_name(&self, name: &str) -> Option<&BTreeSet<OsString>> {
        self.by_name.get(name)
    }

    pub fn parent_ids(&self, parent: &OsStr, name: &str) -> &[PhotoId] {
        self.parents.get(parent).and_then(|names| names.get(name)).map_or(&[], Vec::as_slice)
    }

    pub fn parents(&self) -> impl Iterator<Item = &OsString> {
        self.parents.keys()
    }

    pub fn parent_count(&self) -> usize {
        self.parents.len()
    }
}

/// A map from photos, for a pass over the library that asks about each one in id order.
type ByPhoto<T> = HashMap<PhotoId, T, std::hash::BuildHasherDefault<IdHasher>>;

/// Hashes a photo id as itself in the table's low bits, which is where the table looks first, so
/// ids that follow each other sit next to each other and a pass in id order walks it in order
/// rather than jumping about (a pass over 300 000 photos spent most of its time on that). The top
/// bits, which tag an entry in the table, are mixed so entries still tell each other apart.
#[derive(Default)]
pub(crate) struct IdHasher(u64);

impl std::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) & 0xFE00_0000_0000_0000)
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(*b);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}

/// Where `p` is in memory. The contract of the kept text ([`RuleText`]): a text is used only for the photo at the
/// address it was made for. The catalog's own photos (`Arc<Photo>` contents) stay where they are
/// until `Arc::make_mut` copies one that others hold, which `photo_mut` reports ([`Indexes::text_moved`]; `repair`
/// copies them in bulk and drops every lookup instead);
/// every op that changes a searched field makes the text again ([`Indexes::text_changed`]). A copy
/// of a photo (a candidate tried with other values) is at another address, so it is read from its
/// own fields, never from a text kept for the photo with its id. Only ids and addresses are
/// compared; the address is never turned back into a reference. A catalog read from a snapshot
/// (and then repaired) or cloned starts with no texts at all: they are made when asked.
fn addr(p: &Photo) -> usize {
    std::ptr::from_ref(p).addr()
}

/// What the free-text search looks through for one photo, lower-cased as `str::to_lowercase` does
/// for each field alone: file name, title, caption, camera, lens, location, format, film stock, film camera, film lens, then each
/// keyword, then the name of each person (a named face), separated by NUL. A search word may hold
/// white space (a quoted phrase); one that holds NUL is read from the fields one by one
/// ([`PhotoText::field_contains`]), so no word runs over a field.
pub(crate) struct PhotoText(String);

impl PhotoText {
    /// The fields of `p` that the text joins before its keywords and people.
    fn fields(p: &Photo) -> [&String; 10] {
        let m = &p.meta;
        [&p.file_name, &m.title, &m.caption, &m.camera, &m.lens, &m.location, &p.format, &m.film_stock, &m.film_camera, &m.film_lens]
    }

    pub(crate) fn of(p: &Photo) -> PhotoText {
        let fields = Self::fields(p);
        let people = p.people();
        // (exact for ASCII, which most text is)
        let len = fields
            .iter()
            .map(|f| f.len() + 1)
            .chain(p.meta.keywords.iter().map(|k| k.len() + 1))
            .chain(people.iter().map(|n| n.len() + 1))
            .sum::<usize>()
            .saturating_sub(1);
        let mut text = String::with_capacity(len);
        for (i, field) in fields.into_iter().enumerate() {
            if i > 0 {
                text.push('\0');
            }
            push_lowercase(&mut text, field);
        }
        for k in p.meta.keywords.iter().map(String::as_str).chain(people) {
            text.push('\0');
            push_lowercase(&mut text, k);
        }
        PhotoText(text)
    }

    /// Whether the lower-cased word `t` is in the file name, title, caption, camera, lens,
    /// location, format, film notes, a keyword or the name of a person.
    pub(crate) fn contains(&self, t: &str) -> bool {
        self.0.contains(t)
    }

    /// [`PhotoText::contains`] read from `p`'s fields one by one, for a word that holds NUL: the joined text can't tell
    /// the NUL that separates two fields from one inside a field, and a word never runs over two fields.
    pub(crate) fn field_contains(p: &Photo, t: &str) -> bool {
        Self::fields(p)
            .into_iter()
            .map(String::as_str)
            .chain(p.meta.keywords.iter().map(String::as_str))
            .chain(p.people())
            .any(|f| f.to_lowercase().contains(t))
    }
}

/// A photo's text for a smart album's Text rule: [`crate::rules::rule_text`].
struct RuleText {
    at: usize,
    text: Box<str>,
}

impl RuleText {
    fn of(p: &Photo) -> RuleText {
        RuleText { at: addr(p), text: crate::rules::rule_text(p).into_boxed_str() }
    }
}

fn rekey(m: &mut HashMap<String, HashSet<PhotoId>>, id: PhotoId, old: Option<String>, new: Option<String>) {
    if let Some(k) = old
        && let Some(set) = m.get_mut(&k)
    {
        set.remove(&id);
        if set.is_empty() {
            m.remove(&k);
        }
    }
    if let Some(k) = new {
        m.entry(k).or_default().insert(id);
    }
}

/// Whether `path` is a plain POSIX path, its own identity under [`crate::query::folder_key`]: no
/// `\`, no repeated separator, no `.` or `..` part, no trailing separator.
fn plain_posix(path: &str) -> bool {
    !cfg!(windows)
        && path.starts_with('/')
        && !path.contains('\\')
        && !path.contains("//")
        && !path.contains("/./")
        && !path.contains("/../")
        && !path.ends_with('/')
        && !path.ends_with("/.")
        && !path.ends_with("/..")
}

/// The folder-index key of a file path: its folder as [`crate::folder_of`] spells it, lower-cased
/// (`None` for a bare relative name). A plain POSIX path is cut at its last `/` without building a
/// [`crate::query::folder_key`].
pub fn photo_folder_index_key(path: &str) -> Option<String> {
    let cut = |key: &str| key.rsplit_once('/').map(|(dir, _)| if dir.is_empty() { "/".to_string() } else { dir.to_lowercase() });
    if plain_posix(path) { cut(path) } else { cut(&crate::query::folder_key(path)) }
}

/// The folder-index key of a folder path (as [`photo_folder_index_key`] gives for the files in it).
pub fn folder_index_key(folder: &str) -> String {
    let key = crate::query::folder_key(folder).to_lowercase();
    // a disk's or share's root key ends in `/` (`c:/`, `//srv/share/`); its files' folder key doesn't
    match key.strip_suffix('/') {
        Some(k) if !k.is_empty() => k.to_string(),
        _ => key,
    }
}

/// The name-index key of a file path: its file name, lower-cased (`None`: it has none).
pub fn file_name_index_key(path: &str) -> Option<String> {
    // `/` and `\` both separate on every platform (a catalog can move between them), as for the folder key
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|n| !n.is_empty() && *n != "." && *n != "..").map(str::to_lowercase)
}

/// The exact stem-sidecar key, case-insensitive to protect files on any volume.
pub fn sidecar_stem_key(path: &str) -> String {
    let b = path.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    let windows =
        (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2])) || (b.len() >= 2 && sep(b[0]) && sep(b[1]) && path.contains('\\'));
    if windows && path.contains('\\') {
        std::path::Path::new(&path.replace('\\', "/")).with_extension("xmp").to_string_lossy().to_lowercase()
    } else {
        std::path::Path::new(path).with_extension("xmp").to_string_lossy().to_lowercase()
    }
}

/// The path of a photo's file (`None` for a demo scene).
pub(crate) fn file_path(s: &Source) -> Option<&str> {
    match s {
        Source::File { path } => Some(path),
        Source::Demo { .. } => None,
    }
}

fn sorted(set: Option<&HashSet<PhotoId>>) -> Vec<PhotoId> {
    let mut v: Vec<PhotoId> = set.map(|s| s.iter().copied().collect()).unwrap_or_default();
    v.sort_unstable();
    v
}

/// One keyword of the index: a photo's spelling of it, or a keyword-list entry no photo has.
pub(crate) struct Entry {
    /// As first written: the name a suggestion offers.
    pub(crate) name: String,
    /// `name` in lower case: what suggestion matching and ordering compare.
    pub(crate) lower: String,
    /// Applications on library photos; 0 for a keyword only the list has.
    pub(crate) count: usize,
    /// The row of the first spelling (by name) that folds to the same `lower`.
    pub(crate) group: usize,
}

static NO_KEYWORDS: Vec<usize> = Vec::new();

/// The library's keywords. `keyword_suggestions` runs on every selection change and reads them here.
pub(crate) struct KeywordIndex {
    /// Photo keywords by name, then keyword-list entries no photo has.
    entries: Vec<Entry>,
    /// `entries[..used]` are on photos.
    used: usize,
    /// A group's total usage across its spellings, by group row.
    total: Vec<usize>,
    /// Exact keyword spelling → its row.
    by_name: HashMap<String, usize>,
    /// Lower-case keyword → the row of the first spelling (by name) that folds to it; a keyword
    /// the list holds alone, its own row.
    by_lower: HashMap<String, usize>,
    /// Lower-case keyword → the photos that have it, however it is capitalized.
    photos: HashMap<String, Vec<PhotoId>>,
}

impl KeywordIndex {
    /// The keywords of the library `c` holds.
    fn of(c: &Catalog) -> Self {
        // Most photos have the keywords of many others: each list there is is looked at once, and the photos then only
        // say which list they have.
        let columns = c.columns();
        let pool = &columns.pools.keywords;
        let (counts, _) = columns.count_texts(pool, |chunk| &chunk.keywords, tag::ODD_TEXT);
        let mut count_of: BTreeMap<String, usize> = Default::default();
        let mut keys: HashMap<String, usize> = HashMap::new();
        // the photos of each of `keys`; an id lands once however many times the photo applies the keyword, and whatever
        // spellings it uses
        let mut with: Vec<Vec<PhotoId>> = Vec::new();
        let mut read = |keywords: &mut dyn Iterator<Item = &str>, photos: usize, with: &mut Vec<Vec<PhotoId>>| -> Vec<usize> {
            let key = |k: &str| {
                *count_of.entry(k.to_owned()).or_default() += photos;
                *keys.entry(k.to_lowercase()).or_insert_with(|| {
                    with.push(Vec::new());
                    with.len() - 1
                })
            };
            keywords.map(key).collect()
        };
        let lists: Vec<Vec<usize>> =
            pool.iter().zip(counts).map(|(text, n)| if n == 0 { Vec::new() } else { read(&mut crate::columns::parts(text), n, &mut with) }).collect();
        for (chunk, i, tags) in columns.library() {
            let (Some(id), Some(list)) = (chunk.ids.get(i), chunk.keywords.get(i)) else { continue };
            let own;
            let of = if tags & tag::ODD_TEXT != 0 {
                own = c.photo(*id).map(|p| read(&mut p.meta.keywords.iter().map(String::as_str), 1, &mut with)).unwrap_or_default();
                &own
            } else {
                lists.get(*list as usize).unwrap_or(&NO_KEYWORDS)
            };
            for key in of {
                if let Some(ids) = with.get_mut(*key).filter(|ids| ids.last() != Some(id)) {
                    ids.push(*id);
                }
            }
        }
        let photos: HashMap<String, Vec<PhotoId>> = keys.into_iter().filter_map(|(k, at)| Some((k, std::mem::take(with.get_mut(at)?)))).collect();
        let listed = c.keyword_list.iter().filter(|(key, _)| !photos.contains_key(key.as_str()));
        let mut entries: Vec<Entry> = Vec::new();
        let mut by_name: HashMap<String, usize> = HashMap::new();
        let mut by_lower: HashMap<String, usize> = HashMap::new();
        for (name, count) in count_of {
            let lower = name.to_lowercase();
            let group = *by_lower.entry(lower.clone()).or_insert(entries.len());
            by_name.insert(name.clone(), entries.len());
            entries.push(Entry { name, lower, count, group });
        }
        let used = entries.len();
        for (key, l) in listed {
            let name = l.path.clone();
            let group = entries.len();
            by_name.insert(name.clone(), group);
            by_lower.insert(key.clone(), group);
            entries.push(Entry { name, lower: key.clone(), count: 0, group });
        }
        let mut total = vec![0usize; entries.len()];
        for e in &entries {
            if let Some(t) = total.get_mut(e.group) {
                *t += e.count;
            }
        }
        KeywordIndex { entries, used, by_name, by_lower, total, photos }
    }

    /// Every keyword a photo has, as it was first written, with its application count; sorted by name.
    pub(crate) fn counts(&self) -> impl Iterator<Item = (&str, usize)> {
        self.entries[..self.used].iter().map(|e| (e.name.as_str(), e.count))
    }

    /// The vocabulary suggestions score: every keyword a photo has, then the keyword list's.
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The photos that have `keyword`, however it is capitalized; empty for one no photo has.
    pub(crate) fn photos_of(&self, keyword: &str) -> &[PhotoId] {
        self.photos.get(&keyword.to_lowercase()).map_or(&[], Vec::as_slice)
    }

    /// The row of `keyword` spelled exactly so; every keyword on a library photo has one.
    pub(crate) fn row_of(&self, keyword: &str) -> Option<usize> {
        self.by_name.get(keyword).copied()
    }

    /// The group row of `keyword`, however capitalized.
    pub(crate) fn group_of(&self, keyword: &str) -> Option<usize> {
        self.by_lower.get(&keyword.to_lowercase()).copied()
    }

    /// The total usage of `group`'s spellings.
    pub(crate) fn total_of(&self, group: usize) -> usize {
        self.total.get(group).copied().unwrap_or(0)
    }
}

/// The content photo `p` stands for in the library: its file's hash, without the `:dup<id>` a Duplicate's carries.
/// `None` for a photo with no hash, a virtual copy (the same photo as its master, not another one), a photo in
/// Recently Deleted and one only browsed in Local.
pub(crate) fn content_key(p: &Photo) -> Option<&str> {
    if p.copy_of.is_some() || p.deleted || p.local {
        return None;
    }
    p.content_hash.as_deref().map(|h| h.split(':').next().unwrap_or(h)).filter(|h| !h.is_empty())
}

impl Catalog {
    /// The smart albums that lead back to themselves through the albums they test, worked out once
    /// (by [`crate::AlbumGraph`]) and kept until an album is added, removed or has its rules changed.
    pub(crate) fn looping(&self) -> &BTreeSet<AlbumId> {
        self.index.looping.get_or_init(|| crate::AlbumGraph::of(self.albums.values()).on_a_loop())
    }

    /// Whether the albums on a loop are worked out and kept now (what the tests look at).
    #[cfg(test)]
    pub(crate) fn loops_known(&self) -> bool {
        self.index.looping.get().is_some()
    }

    /// The stack photo `photo` is in.
    pub(crate) fn stack_id_of(&self, photo: PhotoId) -> Option<StackId> {
        let columns = self.columns();
        if columns.odd_stacks {
            // in id order, the first stack listing the photo has it
            return self.stacks.values().find(|s| s.photos.contains(&photo)).map(|s| s.id);
        }
        columns.row_of(photo).map(|row| columns.stack_at(row)).filter(|id| *id != crate::columns::NO_STACK)
    }

    /// Whether album `album`'s own list holds `photo`, by the index (built on first use).
    pub(crate) fn album_lists(&self, album: AlbumId, photo: PhotoId) -> bool {
        let m = self.index.albums.get_or_init(|| self.albums.values().map(|a| (a.id, a.photos.iter().copied().collect())).collect());
        m.get(&album).is_some_and(|s| s.contains(&photo))
    }

    /// `p`'s text for a smart album's Text rule, when `p` is this catalog's own photo: the lower-cased, trimmed text of
    /// [`crate::rules::rule_text`], made for every photo on first use (a smart album's count or
    /// view asks for it photo by photo).
    pub(crate) fn rule_text_of(&self, p: &Photo) -> Option<&str> {
        let m = self.index.rule_text.get_or_init(|| self.photos.values().map(|p| (p.id, RuleText::of(p))).collect());
        let t = m.get(&p.id)?;
        (t.at == addr(p)).then_some(&*t.text)
    }

    /// Whether the Text rules' text has been made (asking for it makes it, so a test cannot look with
    /// [`Catalog::rule_text_of`]).
    #[cfg(test)]
    pub(crate) fn rule_text_made(&self) -> bool {
        self.index.rule_text.get().is_some()
    }

    /// Content → its photos, by the index (built on first use).
    fn contents(&self) -> &HashMap<String, Vec<PhotoId>> {
        self.index.contents.get_or_init(|| {
            let mut m: HashMap<String, Vec<PhotoId>> = HashMap::with_capacity(self.photos.len());
            for p in self.photos.values() {
                if let Some(k) = content_key(p) {
                    m.entry(k.to_string()).or_default().push(p.id);
                }
            }
            m
        })
    }

    /// Whether another photo of the library has the same content as `p` ([`content_key`]).
    pub fn has_same_content(&self, p: &Photo) -> bool {
        content_key(p).is_some_and(|k| self.contents().get(k).is_some_and(|ids| ids.iter().any(|id| *id != p.id)))
    }

    /// Whether ops have to follow photos' contents ([`Catalog::content_moved`]): the index was built (a rule
    /// asked), or a smart album asks (whose count may be followed from a copy of the catalog that built its own).
    /// Else nothing has asked, and a library that never does carries no index.
    pub(crate) fn follows_contents(&self) -> bool {
        self.index.contents.get().is_some()
            || *self.index.contents_asked.get_or_init(|| {
                self.albums.values().any(|a| a.smart.as_ref().and_then(|f| f.rule_set.as_ref()).is_some_and(|r| r.reads("sameContent")))
            })
    }

    /// The content photo `id` stands for now ([`content_key`]).
    pub(crate) fn content_of(&self, id: PhotoId) -> Option<String> {
        self.photos.get(&id).and_then(|p| content_key(p)).map(str::to_string)
    }

    /// The op just applied took photo `id` from content `old` to `new` ([`Catalog::follows_contents`]): the index
    /// follows, and the photos with either content are touched too ([`Catalog::touched_since`]), as whether they
    /// have the same content as another photo may have changed with it.
    pub(crate) fn content_moved(&mut self, id: PhotoId, old: Option<String>, new: Option<String>) {
        if old == new {
            return;
        }
        let built = self.index.contents.get().is_some();
        // (built now if it wasn't: from the catalog as it is, this op included, which holds the same other photos)
        let twins: Vec<PhotoId> =
            [&old, &new].into_iter().flatten().filter_map(|k| self.contents().get(k.as_str())).flatten().copied().filter(|p| *p != id).collect();
        if built {
            self.index.content_changed(id, old.as_deref(), new);
        }
        for p in twins {
            self.note_touched(p);
        }
    }

    fn file_index(&self, which: &str, key: fn(&str) -> Option<String>) -> HashMap<String, HashSet<PhotoId>> {
        let t = web_time::Instant::now();
        let mut m: HashMap<String, HashSet<PhotoId>> = HashMap::new();
        for p in self.photos.values() {
            if let Source::File { path } = &p.source
                && let Some(k) = key(path)
            {
                m.entry(k).or_default().insert(p.id);
            }
        }
        log::info!("catalog: {which} index built for {} photos in {:.1} ms", self.photos.len(), t.elapsed().as_secs_f64() * 1e3);
        m
    }

    /// The photos whose file is directly in the folder with key `folder_key` (from
    /// [`photo_folder_index_key`] or [`folder_index_key`]), whatever their state, sorted by id.
    /// The grouping ignores letter case: callers compare exact paths themselves. The first query
    /// builds the index in one pass over the library; it costs about one set entry per photo.
    pub fn photos_in_folder_any_case(&self, folder_key: &str) -> Vec<PhotoId> {
        sorted(self.index.folders.get_or_init(|| self.file_index("folder", photo_folder_index_key)).get(folder_key))
    }

    /// Exact in-library path references for an interactive review. Reuse the maintained folder
    /// index if already warm; never build a whole-library index synchronously just for this review.
    /// Refuse if the cold catalog or warm folder candidate set exceeds the given work bound.
    pub fn bounded_exact_library_path(&self, path: &str, max_scan: usize, max_matches: usize) -> Option<Vec<PhotoId>> {
        let mut ids = Vec::new();
        let mut collect = |photo: &Photo| {
            if photo.library_file() == Some(path) {
                if ids.len() >= max_matches {
                    return None;
                }
                ids.push(photo.id);
            }
            Some(())
        };
        if let Some(folders) = self.index.folders.get() {
            let key = photo_folder_index_key(path)?;
            if let Some(candidates) = folders.get(&key) {
                if candidates.len() > max_scan {
                    return None;
                }
                for id in candidates {
                    if let Some(photo) = self.photo(*id) {
                        collect(photo)?;
                    }
                }
            }
        } else {
            if self.len() > max_scan {
                return None;
            }
            for photo in self.photos() {
                collect(photo)?;
            }
        }
        ids.sort_unstable_by_key(|id| id.0);
        Some(ids)
    }

    /// The photos whose file is named `name_lower` (lower-cased, as [`file_name_index_key`] gives),
    /// whatever their state, sorted by id. The grouping ignores letter case: callers compare exact
    /// names themselves. The first query builds the index in one pass over the library; it costs
    /// about one set entry per photo.
    pub fn photos_named_any_case(&self, name_lower: &str) -> Vec<PhotoId> {
        sorted(self.index.names.get_or_init(|| self.file_index("name", file_name_index_key)).get(name_lower))
    }

    /// All File pathname claims, rebuilt on first use and maintained by file_changed
    /// through the same op paths as the other derived file indexes.
    #[cfg(unix)]
    pub fn source_admission_paths(&self) -> &SourceAdmissionPaths {
        self.index.source_admission.get_or_init(|| {
            let mut index = SourceAdmissionPaths::default();
            for photo in self.photos() {
                if let Some(path) = file_path(&photo.source) {
                    index.insert(photo.id, path);
                }
            }
            index
        })
    }

    /// Build once, then keep the sidecar stem index up to date as files move.
    /// Calling this when opening an auto-write cull run keeps the first key fast.
    pub fn warm_sidecar_stems(&self) {
        let _ = self.sidecar_stems();
    }

    fn sidecar_stems(&self) -> &HashMap<String, Vec<PhotoId>> {
        self.index.stems.get_or_init(|| {
            let mut index: HashMap<String, Vec<PhotoId>> = HashMap::new();
            for photo in self.photos() {
                if let Some(path) = file_path(&photo.source) {
                    index.entry(sidecar_stem_key(path)).or_default().push(photo.id);
                }
            }
            index
        })
    }

    /// Find all files mapped to the same case-folded stem sidecar.
    pub fn photos_with_sidecar_stem(&self, key: &str) -> &[PhotoId] {
        self.sidecar_stems().get(key).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn synonym_depth(&self) -> usize {
        *self.index.synonym_depth.get_or_init(|| {
            self.listed_keywords()
                .filter(|entry| !entry.info.synonyms.is_empty())
                .map(|entry| entry.path.matches(crate::keywords::SEP).count() + 1)
                .max()
                .unwrap_or_default()
        })
    }

    /// The library's keywords, by the index (built on first use).
    pub(crate) fn keyword_index(&self) -> &KeywordIndex {
        self.index.keywords.get_or_init(|| KeywordIndex::of(self))
    }
}
