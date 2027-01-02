//! The LightCraft library (catalog).
//!
//! State changes only through [`Op`]s. [`Catalog::apply`] returns the inverse op, which gives:
//! - **persistence**: ops are appended to a log (JSON lines) and replayed on load after the last
//!   snapshot — crash-safe and diff-friendly (see [`journal`]);
//! - **undo/redo**: the engine keeps inverse ops;
//! - **determinism**: replaying the log reproduces the state exactly (property-tested).
//!
//! **Catalog format version** ([`journal::VERSION`], see [`journal`] → *Format versions*): adding
//! an [`Op`] variant or a serialized field means bumping it. Newer builds read every older format
//! (and upgrade it on open); older builds refuse a newer library with [`CatalogError::Newer`]
//! instead of reading part of it.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod album_photos;
pub mod bursts;
mod columns;
pub mod cull_receipt;
pub mod dates;
#[doc(hidden)]
pub mod fault;
pub mod folders;
mod index;
pub mod journal;
pub mod keywords;
pub mod lightroom_identity;
pub mod listing;
pub mod local;
pub mod lock;
#[cfg(not(target_arch = "wasm32"))]
mod log_writer;
pub mod model;
pub mod opened_folder;
pub mod pairs;
mod photo_map;
pub mod query;
pub mod rules;
pub mod safe_file;
pub mod search;
mod segments;
pub mod settings;
pub mod shared;
pub mod stacks;
pub mod stops;
pub mod store;
pub mod tallies;
pub mod tally;

use std::collections::BTreeMap;
use std::sync::Arc;

pub use album_photos::AlbumRun;
pub use columns::{GearCounts, LibraryCounts, transfer_pair_compatible};
pub use dates::{DateRun, GroupBy};
pub use folders::{FolderNode, FolderRecord};
#[cfg(unix)]
pub use index::SourceAdmissionPaths;
use index::file_path;
pub use index::{file_name_index_key, folder_index_key, photo_folder_index_key, sidecar_stem_key, source_parent, source_path_key};
pub use journal::{Journal, LoadReport, PersistStats, PreparedBackup, SnapshotPolicy, SnapshotTiming};
pub use keywords::KeywordNode;
use lightcraft_develop::{DenoiseModelPin, DevelopSettings};
pub use listing::{ListPatch, Listing, Refreshed};
pub use local::{DEFAULT_FORGET_DAYS, ForgetPlan, LocalRecords, folder_of};
pub use lock::{LibraryLock, LockError, LockOwner};
pub use model::*;
pub use opened_folder::OpenedFolder;
pub use query::{DateGroup, Filter, Person, RatingOp, Sort, SortKey, mix64};
pub use rules::{Match, Rule, RuleSet};
pub use segments::{BackupPin, BackupReport, Damaged, FOLDER as SEGMENTS_FOLDER, LoadProgress, Lost, Point};
use serde::{Deserialize, Serialize};
pub use settings::LibrarySettings;
pub use store::{FsStore, MemStore, Store};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CatalogError {
    #[error("no such photo {0:?}")]
    NoPhoto(PhotoId),
    #[error("no such album {0:?}")]
    NoAlbum(AlbumId),
    #[error("no such stack {0:?}")]
    NoStack(StackId),
    #[error("invalid: {0}")]
    Invalid(String),
    /// A keyword of that name is there already: moving or renaming onto it would merge the two.
    #[error("there is a keyword “{0}” already")]
    KeywordExists(String),
    #[error("corrupt catalog data: {0}")]
    Corrupt(String),
    #[error("catalog storage: {0}")]
    Io(String),
    /// A file of the library is missing, short or damaged. Nothing was read into the session and nothing was modified.
    #[error("{0}")]
    Damaged(Box<Damaged>),
    /// The library was written by a newer LightCraft (a newer catalog format, or a change this
    /// version doesn't know). Nothing was read into the session and nothing was modified.
    #[error("this library was written by a newer version of {name} ({0}); update {name} to open it. The library was left unchanged.", name = lightcraft_product::NAME)]
    Newer(String),
    /// A future format from the upstream LightCraft app, refused without modifying the library.
    #[error("this library was written by a newer version of {name} ({0}); update {name} to open it. The library was left unchanged.", name = lightcraft_product::UPSTREAM)]
    NewerUpstream(String),
    /// A batch failed, and rolling back what it had applied failed too: the catalog is not as it was, and part of
    /// the batch stays. `remaining` is what is left of the rollback (applied in order, it takes the catalog back to
    /// where it was before the batch), so the change can still be undone, and the batch itself is the record to keep
    /// of it: replaying the batch from the same catalog fails the same way and leaves the same changes.
    #[error("{cause}; the change was only partly taken back, so part of it stays")]
    PartlyApplied { cause: Box<CatalogError>, remaining: Box<Op> },
}

pub type Result<T> = std::result::Result<T, CatalogError>;

/// Maximum History entries kept per photo.
pub const HISTORY_LIMIT: usize = 200;

/// The label of the History step a photo's first edit in History adds at the bottom: the photo's settings before that
/// edit, to go back to (#4203), marked [`HistoryStep::start`]. Trimming to [`HISTORY_LIMIT`] keeps it and drops the
/// oldest edits after it. The engine refuses this label for an edit; an older version did not, so its catalogs and
/// journals can hold an ordinary edit labelled this way, unmarked, which History keeps and trims as an edit.
pub const IMPORT_STEP: &str = "Import";

/// The History steps to drop so that `history` keeps [`HISTORY_LIMIT`]: the oldest, except a starting step
/// ([`HistoryStep::start`]) at the bottom, which stays (with a limit of at least two, there is always an edit to drop
/// instead).
pub(crate) fn history_overflow(history: &[HistoryStep]) -> std::ops::Range<usize> {
    let n = history.len().saturating_sub(HISTORY_LIMIT);
    let from = usize::from(n > 0 && history.first().is_some_and(|s| s.start));
    from..from + n
}

/// Every catalog mutation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    AddPhoto {
        photo: Box<Photo>,
    },
    RemovePhoto {
        id: PhotoId,
    },
    SetRating {
        id: PhotoId,
        rating: u8,
    },
    SetFlag {
        id: PhotoId,
        flag: Flag,
    },
    SetLabel {
        id: PhotoId,
        label: Option<ColorLabel>,
    },
    SetDevelop {
        id: PhotoId,
        #[serde(serialize_with = "shared::serialize", deserialize_with = "shared::deserialize")]
        settings: Arc<DevelopSettings>,
        label: String,
        edited: Option<String>,
    },
    SetMeta {
        id: PhotoId,
        meta: Box<Meta>,
    },
    SetDeleted {
        id: PhotoId,
        deleted: bool,
    },
    /// Browsed-only (`true`) or part of the library.
    SetLocal {
        id: PhotoId,
        local: bool,
    },
    SetVersions {
        id: PhotoId,
        versions: Vec<Version>,
    },
    SetHistory {
        id: PhotoId,
        history: Vec<HistoryStep>,
    },
    /// Append one History entry (dropping the oldest beyond [`HISTORY_LIMIT`]). Logged instead of
    /// a full `SetHistory` so each edit costs one step in the op log.
    PushHistory {
        id: PhotoId,
        step: HistoryStep,
    },
    /// Move the History cursor (see [`Photo::history_cursor`]) without changing the steps.
    SetHistoryCursor {
        id: PhotoId,
        #[serde(default)]
        cursor: Option<usize>,
    },
    AddAlbum {
        album: Album,
    },
    RemoveAlbum {
        id: AlbumId,
    },
    RenameAlbum {
        id: AlbumId,
        name: String,
    },
    MoveAlbum {
        id: AlbumId,
        parent: Option<AlbumId>,
    },
    /// Where the album stands among its siblings (`None`: by name). Format version 3.
    SetAlbumOrder {
        id: AlbumId,
        order: Option<u32>,
    },
    SetAlbumPhotos {
        id: AlbumId,
        photos: Vec<PhotoId>,
    },
    /// Take photos out of an album, then put others in at these places of the list. Logged instead of the whole list,
    /// which a large album would repeat for every photo added. Format version 1001.
    ChangeAlbumPhotos {
        id: AlbumId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        out: Vec<PhotoId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        put: Vec<AlbumRun>,
    },
    /// The album's Custom Order ([`Album::photo_order`]; empty clears it). Ids that aren't members
    /// and repeats are dropped. Format version 16.
    SetAlbumPhotoOrder {
        id: AlbumId,
        order: Vec<PhotoId>,
    },
    SetAlbumCover {
        id: AlbumId,
        cover: Option<PhotoId>,
    },
    /// Replace a smart album's rules.
    SetAlbumRules {
        id: AlbumId,
        rules: Box<Filter>,
    },
    AddStack {
        stack: Stack,
    },
    RemoveStack {
        id: StackId,
    },
    /// Replace a stack's members (first = top) and collapsed state.
    SetStack {
        id: StackId,
        photos: Vec<PhotoId>,
        collapsed: bool,
    },
    /// Set a photo's capture time (ISO 8601 local time; `None` = unknown).
    SetCaptured {
        id: PhotoId,
        captured: Option<String>,
    },
    /// Evidence about the exact current displayed date, without changing the
    /// date or scheduling a metadata sidecar write. Format version 1005.
    SetCaptureProvenance {
        id: PhotoId,
        captured: Option<String>,
        provenance: CaptureProvenance,
    },
    /// Assisted culling scores.
    SetAnalysis {
        id: PhotoId,
        analysis: Option<crate::Analysis>,
    },
    /// Say where an automatic stack begins ([`Photo::stop_hint`]). Format version 1001.
    SetStopHint {
        id: PhotoId,
        hint: StopHint,
    },
    /// What reading a photo's file told, short of new content: when it was last changed, its quick hash and, once
    /// the whole file has been read, its content hash. Replaces all three. Format version 1001.
    SetFileFacts {
        id: PhotoId,
        #[serde(default)]
        modified: Option<i64>,
        #[serde(default)]
        quick_hash: Option<String>,
        #[serde(default)]
        content_hash: Option<String>,
    },
    /// Rename a photo: its file name and the source it points to. Applying the op never touches
    /// the disk — the engine moves the file before it commits (and on undo/redo).
    SetFile {
        id: PhotoId,
        file_name: String,
        source: Source,
    },
    /// Point a photo at its file's new location (a moved or renamed original found again). Unlike
    /// [`Op::SetFile`], undo and redo never move files.
    Relink {
        id: PhotoId,
        file_name: String,
        source: Source,
        /// The file's format when it changes too (Convert to DNG or a fresh probe).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        /// A fresh probe's media kind; omitted by older journals and path-only moves.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<MediaKind>,
    },
    /// What a photo's file is now (after it changed on disk: Reload).
    SetContent {
        id: PhotoId,
        width: u32,
        height: u32,
        file_size: u64,
        #[serde(default)]
        content_hash: Option<String>,
        /// Why the file can only be shown from its embedded preview (see [`Photo::preview_only`]);
        /// `None` = its raw data decodes (or it isn't a raw).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_only: Option<String>,
        /// The app version that decided `preview_only` (see [`Photo::preview_checked`]); also
        /// retained for supported ORF files so their withdrawal recheck runs only once.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        preview_checked: String,
    },
    /// The verified raw and DNG hashes paired by a conversion or legacy Restore.
    SetDngOrigin {
        id: PhotoId,
        origin: Option<Box<(String, String)>>,
    },
    /// The lens data a photo's file carries (what Reload finds when it was read after import).
    SetEmbeddedLens {
        id: PhotoId,
        lens: Option<Box<lightcraft_develop::EmbeddedLens>>,
    },
    /// Remember a lens lookup miss or pending database replacement (see [`Photo::lens_checked`]).
    /// This bookkeeping affects neither tallies nor rendering.
    SetLensChecked {
        id: PhotoId,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        checked: String,
    },
    /// The photo's profile when another app's XMP sidecar (one without LightCraft's develop settings) was last read into
    /// it ([`Photo::sidecar_read_profile`]; `None` = none since, or a save wrote LightCraft's settings over it).
    /// Bookkeeping: nothing a tally or a render depends on.
    SetSidecarReadProfile {
        id: PhotoId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
    },
    /// A raw's as-shot white balance (Kelvin, tint) as its file reads now: what a decode or Reload finds when the
    /// camera's colour matrices give the file a Kelvin scale it was imported without (issue #730). Bookkeeping,
    /// not an edit: the look does not change, only the As Shot readout.
    SetAsShotWb {
        id: PhotoId,
        wb: Option<(f64, f64)>,
    },
    /// Source white balance verified from the file when its camera and catalog metadata disagree.
    SetSourceWb {
        id: PhotoId,
        wb: Option<(f64, f64)>,
        relative: Option<bool>,
    },
    /// The name shown for a colour label (`None` = its colour's name).
    SetLabelName {
        label: ColorLabel,
        name: Option<String>,
    },
    /// When a Local folder was last browsed (ISO 8601; `None` = forget the time). Not an undo
    /// step: it drives forgetting untouched Local records (see [`local`]).
    SetBrowsed {
        folder: String,
        at: Option<String>,
    },
    /// List a keyword in the library's keyword list with these attributes, or take it off the list
    /// (`None`; photos that carry it keep it). Format version 4.
    SetKeyword {
        path: String,
        info: Option<keywords::KeywordInfo>,
    },
    /// What the library keeps about one of its folders (see [`folders::FolderRecord`]), under
    /// its identity ([`query::folder_key`]); `None` or an empty record = keep nothing.
    SetFolderRecord {
        folder: String,
        record: Option<FolderRecord>,
    },
    /// What the library decides for everyone who opens it. Format version 1001.
    SetLibrarySettings {
        settings: LibrarySettings,
    },
    /// Catalog-local compare-and-set of automatic XMP's desired mirror state.
    /// Engine-internal: never an independent user undo step. An obsolete receipt
    /// is a no-op and cannot acknowledge a later edit.
    SetXmpIntent {
        id: PhotoId,
        expected: Option<XmpIntent>,
        value: Option<XmpIntent>,
    },
    /// Internal marks-only recovery authority, never an independent user edit.
    SetCullReceipt {
        receipt: Option<Box<cull_receipt::CullReceipt>>,
    },
    /// A one-time system adoption on a proven clean prior-format owner. No user inverse.
    AdoptEmptyLightroomIndex,
    /// Exact migration identity delta, in the same batch as the imported catalog records.
    LightroomIdentityDelta {
        delta: Arc<lightroom_identity::LightroomDelta>,
        reverse: bool,
    },
    /// Several ops as one step (undo applies the inverses in reverse).
    Batch {
        ops: Vec<Op>,
    },
}

/// A pending generation remains until the exact corresponding write is acknowledged.
/// The clean tombstone retains the last generation across restart and compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmpIntent {
    pub version: u64,
    pub pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    photos: photo_map::PhotoMap,
    albums: BTreeMap<AlbumId, Album>,
    next_photo: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    xmp_intents: Arc<BTreeMap<PhotoId, XmpIntent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_cull_receipt: Option<Box<cull_receipt::CullReceipt>>,
    #[serde(default, skip_serializing_if = "lightroom_identity::LightroomIdentity::is_legacy")]
    lightroom_identity: lightroom_identity::LightroomIdentity,
    next_album: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    stacks: BTreeMap<StackId, Stack>,
    #[serde(default)]
    next_stack: u64,
    /// Custom colour label names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    label_names: BTreeMap<ColorLabel, String>,
    /// When each Local folder was last browsed (folder path → ISO 8601), see [`local`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    browsed: BTreeMap<String, String>,
    /// Keywords listed on their own or given attributes, by lower-case path (see [`keywords`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    keyword_list: BTreeMap<String, keywords::ListedKeyword>,
    /// What the library keeps about its folders (folder identity → record), see [`folders`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    folder_records: BTreeMap<String, FolderRecord>,
    /// Which files are one photo and which photos are one stack, see [`settings`].
    #[serde(default, skip_serializing_if = "LibrarySettings::is_default")]
    settings: LibrarySettings,
    /// Segmentation grids shared by this snapshot's masks: each distinct grid's data once, in
    /// first-appearance order, referenced by index from the masks ([`lightcraft_develop::\
    /// SegMask::grid`] is a position here). A serialization detail of snapshots
    /// ([`journal`]): never held in the live catalog — [`Catalog::repair`] resolves the
    /// references and clears the table when a snapshot is read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    grids: Vec<Arc<str>>,
    /// Increments on every applied op, and when a batch fails and part of it stays ([`CatalogError::PartlyApplied`]): the
    /// catalog changed, so what is keyed by the revision is out of date.
    #[serde(skip)]
    pub revision: u64,
    /// Which photos the latest ops touched ([`Catalog::touched_since`]).
    #[serde(skip)]
    changes: Changes,
    /// Lookups derived from the above (never saved), see [`index`].
    #[serde(skip)]
    index: index::Indexes,
    /// What filters, sorts and counts read of the photos, see [`columns`].
    #[serde(skip)]
    kept: columns::Kept,
    /// Each smart album's rules ready to run (cheapest rule first), worked out when first asked and
    /// forgotten when an op adds or removes an album or changes rules.
    #[serde(skip)]
    plans: PlansMemo,
    /// When the photos of each segment on disk last changed, see [`segments`].
    #[serde(skip)]
    stamps: segments::Stamps,
}

/// What of a photo an op changed: enough to tell which tallies of the library an edit leaves as they were (a
/// rating changes no folder's count; a slider changes none at all).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Aspects(u32);

impl Aspects {
    pub const NONE: Aspects = Aspects(0);
    pub const RATING: Aspects = Aspects(1);
    pub const FLAG: Aspects = Aspects(1 << 1);
    pub const LABEL: Aspects = Aspects(1 << 2);
    /// Develop settings, versions and history.
    pub const DEVELOP: Aspects = Aspects(1 << 3);
    /// Title, caption, keywords, people, place and the rest of the metadata.
    pub const META: Aspects = Aspects(1 << 4);
    pub const CAPTURED: Aspects = Aspects(1 << 5);
    /// Where its file is.
    pub const FILE: Aspects = Aspects(1 << 6);
    pub const ANALYSIS: Aspects = Aspects(1 << 7);
    /// Whether it is in the library at all: added, removed, deleted, restored, taken in from Local.
    pub const PRESENCE: Aspects = Aspects(1 << 8);
    /// The keyword list (keywords on their own and their attributes).
    /// Changes to searchable synonyms also invalidate queries across photos.
    pub const KEYWORD_LIST: Aspects = Aspects(1 << 9);
    /// The photo's keywords. An op that changes them says [`Aspects::META`] too, so what reads all the metadata
    /// needs no more; what reads only keywords (the keyword tree and index) reads this one, and a title, a place
    /// or a face region set leaves it as it was.
    pub const KEYWORDS: Aspects = Aspects(1 << 10);
    /// The camera, lens and film notes (the camera, lens, film stock, film camera and film lens fields of
    /// [`Meta`]). An op that changes them says [`Aspects::META`] too, as for [`Aspects::KEYWORDS`].
    pub const GEAR: Aspects = Aspects(1 << 11);
    /// The stack the photo is in: which one, its place there, whether the stack is collapsed. No fact of the photo's
    /// own: what is counted from the photos alone doesn't read it.
    pub const STACK: Aspects = Aspects(1 << 12);
    /// The regular albums that hold the photo and its place in them, or something of an album itself (its name, its
    /// folder, its rules). No fact of the photo's own, as [`Aspects::STACK`].
    pub const ALBUM: Aspects = Aspects(1 << 13);
    /// What the library keeps about its folders ([`FolderRecord`]): the names a folder tree shows.
    pub const FOLDER_RECORD: Aspects = Aspects(1 << 14);
    /// The colour labels' own names, which a rule can ask for.
    pub const LABEL_NAME: Aspects = Aspects(1 << 15);
    /// Everything: the photo may count differently for any tally.
    pub const ALL: Aspects = Aspects(u32::MAX);

    pub const fn with(self, other: Aspects) -> Aspects {
        Aspects(self.0 | other.0)
    }

    /// These, but for `other`.
    pub const fn without(self, other: Aspects) -> Aspects {
        Aspects(self.0 & !other.0)
    }

    /// Whether any of `other` is among these.
    pub const fn any_of(self, other: Aspects) -> bool {
        self.0 & other.0 != 0
    }
}

/// The most photos remembered as touched; older changes are then answered with "anything may have changed".
const MAX_TOUCHED: usize = 8192;
/// The most photos an album op names one by one. One about more (a whole shoot put in an album) is remembered as an op
/// that may have changed what any photo matches: whoever follows changes gives up far below this anyway.
const MAX_MEMBERS_TOUCHED: usize = 1024;

/// The names Lightroom Classic's default colour label set gives the colours in German, French,
/// Spanish and Italian, as it writes them into a catalog (`Adobe_images.colorLabels`) and into
/// `xmp:Label` (issue #4560). The set takes the names in the interface language when it is chosen and
/// keeps them, so a catalog made in German says `Rot` for red. Observed, not derived: the Spanish and
/// Italian names are feminine (`Roja`, `Rossa`). No name stands for two colours; Italian green is
/// Spanish `Verde`.
const LIGHTROOM_LABEL_NAMES: [(&str, ColorLabel); 19] = [
    ("Rot", ColorLabel::Red),
    ("Gelb", ColorLabel::Yellow),
    ("Grün", ColorLabel::Green),
    ("Blau", ColorLabel::Blue),
    ("Lila", ColorLabel::Purple),
    ("Rouge", ColorLabel::Red),
    ("Jaune", ColorLabel::Yellow),
    ("Vert", ColorLabel::Green),
    ("Bleu", ColorLabel::Blue),
    ("Violet", ColorLabel::Purple),
    ("Roja", ColorLabel::Red),
    ("Amarilla", ColorLabel::Yellow),
    ("Verde", ColorLabel::Green),
    ("Azul", ColorLabel::Blue),
    ("Púrpura", ColorLabel::Purple),
    ("Rossa", ColorLabel::Red),
    ("Gialla", ColorLabel::Yellow),
    ("Blu", ColorLabel::Blue),
    ("Viola", ColorLabel::Purple),
];

/// [`Catalog::plans`] as last worked out: derived from the albums, like [`index::Indexes`], so no
/// part of what a catalog is; a copy starts without it.
#[derive(Default)]
struct PlansMemo {
    plans: std::sync::OnceLock<std::collections::HashMap<AlbumId, query::Prepared>>,
    guard: std::sync::OnceLock<bool>,
}

impl Clone for PlansMemo {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for PlansMemo {
    fn eq(&self, _: &PlansMemo) -> bool {
        true
    }
}

impl std::fmt::Debug for PlansMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlansMemo")
    }
}

/// What [`resolve_grids`] has made of each value with references so far: the value as read (held
/// here so its address stays its own), what it resolved to and how many dangling references it
/// held. Holders that shared a value before resolving share the result, whatever else is between
/// them (a photo's settings and its last history step, with the earlier steps in between).
type ResolvedGrids = std::collections::HashMap<*const DevelopSettings, (Arc<DevelopSettings>, Arc<DevelopSettings>, usize)>;

/// Resolves the shared-grid references of one settings holder (see [`Photo::settings_holders`])
/// against a snapshot's grid table: each referenced mask takes its
/// grid's data and the reference is cleared. A reference past the table (a damaged snapshot)
/// leaves the mask empty — it renders nothing, like any other damaged grid. Data present on the
/// mask itself wins over a stray reference. Returns the dangling count added to `dangling`.
///
/// Settings that refer to no grid (nearly all of them) are left alone, so a value shared by many
/// holders stays shared: [`Arc::make_mut`] would copy it for each. A value with references is
/// resolved once (`done`): every holder that held it takes the same result, which is handed to
/// [`shared::settings`], so holders that are equal once resolved share one value too.
fn resolve_grids(settings: &mut Arc<DevelopSettings>, grids: &[Arc<str>], dangling: usize, done: &mut ResolvedGrids) -> usize {
    let mut referenced = false;
    settings.visit_seg_masks(&mut |m| referenced |= m.grid.is_some());
    if !referenced {
        return dangling;
    }
    if let Some((_, resolved, dangled)) = done.get(&Arc::as_ptr(settings)) {
        *settings = resolved.clone();
        return dangling + dangled;
    }
    let original = settings.clone();
    let mut dangled = 0usize;
    Arc::make_mut(settings).visit_seg_masks_mut(&mut |m| {
        if let Some(i) = m.grid.take() {
            match (m.data.is_empty(), grids.get(i as usize)) {
                (true, Some(data)) => m.data = data.clone(),
                (true, None) => dangled += 1,
                (false, _) => {}
            }
        }
    });
    *settings = shared::settings(settings.clone());
    done.insert(Arc::as_ptr(&original), (original, settings.clone(), dangled));
    dangling + dangled
}

/// The photos the latest ops touched, each with the revision the op made and what of the photo it changed. Oldest first.
#[derive(Clone, Debug, Default)]
struct Notes {
    notes: std::collections::VecDeque<(u64, PhotoId, Aspects)>,
    /// Changes up to this revision are no longer all in `notes`.
    floor: u64,
}

impl Notes {
    fn push(&mut self, made: u64, id: PhotoId, what: Aspects) {
        self.notes.push_back((made, id, what));
        while self.notes.len() > MAX_TOUCHED {
            if let Some((revision, _, _)) = self.notes.pop_front() {
                self.floor = revision;
            }
        }
    }

    /// Take back what was noted for revision `made`, which nothing earlier has. A note the cap already dropped stays
    /// dropped, which only says less than is known, as the cap does.
    fn take_back(&mut self, made: u64) {
        while self.notes.back().is_some_and(|(r, _, _)| *r == made) {
            self.notes.pop_back();
        }
    }

    fn since(&self, revision: u64) -> impl Iterator<Item = &(u64, PhotoId, Aspects)> {
        self.notes.iter().rev().take_while(move |(r, _, _)| *r > revision)
    }

    fn aspects_since(&self, revision: u64) -> Aspects {
        self.since(revision).fold(Aspects::NONE, |all, (_, _, a)| all.with(*a))
    }
}

/// The latest revisions made by ops that changed something no photo carries.
#[derive(Clone, Copy, Debug, Default)]
struct Marks {
    /// What any photo matches may have changed, for photos nobody named: a smart album's rules, a keyword's synonyms, a
    /// label's name, an album of very many photos.
    broad: u64,
    /// Each with the aspect that says so.
    keyword_list: u64,
    stacks: u64,
    albums: u64,
    folder_records: u64,
    label_names: u64,
}

impl Marks {
    /// All of them at `revision`: anything may have changed.
    fn all(revision: u64) -> Marks {
        Marks { broad: revision, keyword_list: revision, stacks: revision, albums: revision, folder_records: revision, label_names: revision }
    }

    fn aspects_since(&self, revision: u64) -> Aspects {
        [
            (self.keyword_list, Aspects::KEYWORD_LIST),
            (self.stacks, Aspects::STACK),
            (self.albums, Aspects::ALBUM),
            (self.folder_records, Aspects::FOLDER_RECORD),
            (self.label_names, Aspects::LABEL_NAME),
        ]
        .into_iter()
        .filter(|(made, _)| *made > revision)
        .fold(Aspects::NONE, |all, (_, a)| all.with(a))
    }
}

/// A short memory of what the latest ops changed, so that what is derived from the catalog (the grid's list) can
/// follow a small edit without being worked out again from every photo.
#[derive(Clone, Debug, Default)]
struct Changes {
    /// The photos whose own facts changed.
    photos: Notes,
    /// The photos put in a stack or an album, taken out or moved there. Kept apart, so that stacking a whole library
    /// doesn't push out what is known of the photos themselves.
    groups: Notes,
    /// What the op being applied changes of its photo.
    now: Aspects,
    marks: Marks,
    /// The revision the last op recorded here made. When the catalog's revision is another, it was set from
    /// outside (a library just loaded takes a range of its own, so that nothing kept from another library is
    /// taken for this one's): nothing is known of how the catalog got to where it is.
    seen: u64,
    /// The inverses of a failed batch's ops that could not be applied when it was rolled back, in the order they
    /// are to be applied (see [`CatalogError::PartlyApplied`]). Empty unless a rollback is under way or has just
    /// failed; [`Catalog::apply`] hands it out.
    leftover: Vec<Op>,
}

impl Changes {
    /// Nothing is known of what came before `revision`.
    fn from(revision: u64) -> Changes {
        let notes = Notes { floor: revision, ..Default::default() };
        Changes { photos: notes.clone(), groups: notes, marks: Marks::all(revision), seen: revision, ..Default::default() }
    }

    /// The op that makes revision `made` may change what is known of any photo, and doesn't say of which.
    fn forget(&mut self, made: u64) {
        let notes = Notes { floor: made, ..Default::default() };
        (self.photos, self.groups, self.marks) = (notes.clone(), notes, Marks::all(made));
    }
}

impl PartialEq for Changes {
    /// Two catalogs are the same catalog whatever each remembers of how it got there.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// `op` and, when it is a batch, the ops in it (nested batches too), each alone and in the order the batch lists them.
fn unbatch(op: Op, out: &mut Vec<Op>) {
    match op {
        Op::Batch { ops } => ops.into_iter().for_each(|op| unbatch(op, out)),
        op => out.push(op),
    }
}

/// The photos that make `new` another list of an album's photos than `old`: those only one of them has and, when the
/// others are not in the same order, the ones that changed place. The rest stand in both as they did, among themselves.
fn moved_members(old: &[PhotoId], new: &[PhotoId]) -> Vec<PhotoId> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (old.get(head..).unwrap_or_default(), new.get(head..).unwrap_or_default());
    let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (old.get(..old.len() - tail).unwrap_or_default(), new.get(..new.len() - tail).unwrap_or_default());
    if let ([first, up @ ..], [down @ .., last]) = (old, new)
        && first == last
        && up == down
    {
        return vec![*first];
    }
    if let ([down @ .., last], [first, up @ ..]) = (old, new)
        && first == last
        && up == down
    {
        return vec![*first];
    }
    let (was, is): (std::collections::HashSet<PhotoId>, std::collections::HashSet<PhotoId>) =
        (old.iter().copied().collect(), new.iter().copied().collect());
    let in_order = old.iter().filter(|p| is.contains(p)).eq(new.iter().filter(|p| was.contains(p)));
    let mut moved: Vec<PhotoId> = if in_order { was.symmetric_difference(&is).copied().collect() } else { was.union(&is).copied().collect() };
    moved.sort_unstable();
    moved
}

impl Catalog {
    pub fn new() -> Catalog {
        Catalog { next_photo: 1, next_album: 1, next_stack: 1, ..Default::default() }
    }

    /// Only a genuinely new ephemeral session has an authoritative empty identity domain.
    /// Deserialization and `new()` remain unadopted for log-only and historical owners.
    pub fn new_ephemeral() -> Catalog {
        Catalog { lightroom_identity: lightroom_identity::LightroomIdentity::ready_empty(), ..Self::new() }
    }

    pub fn lightroom_identity(&self) -> &lightroom_identity::LightroomIdentity {
        &self.lightroom_identity
    }

    pub(crate) fn retire_lightroom_identity(&mut self) -> bool {
        let changed = !matches!(self.lightroom_identity, lightroom_identity::LightroomIdentity::Unavailable);
        self.lightroom_identity = lightroom_identity::LightroomIdentity::Unavailable;
        changed
    }

    pub(crate) fn retire_lightroom_for_restore(&mut self) {
        if !matches!(self.lightroom_identity, lightroom_identity::LightroomIdentity::Ready(_)) {
            self.retire_lightroom_identity();
        }
    }

    pub(crate) fn initialize_empty_lightroom_identity(&mut self) -> Result<()> {
        if !self.lightroom_identity.is_legacy() || self.photos.values().any(|p| p.copy_of.is_some()) || !self.albums.is_empty() {
            return Err(CatalogError::Invalid("Lightroom identity cannot be adopted for this catalog state".into()));
        }
        self.lightroom_identity = lightroom_identity::LightroomIdentity::ready_empty();
        Ok(())
    }

    // ---- ids

    // (saturating: a counter a damaged snapshot left at the top hands out its last id again, which
    // the op that adds it then refuses as taken, rather than overflowing)
    pub fn alloc_photo_id(&mut self) -> PhotoId {
        let id = PhotoId(self.next_photo.max(1));
        self.next_photo = id.0.saturating_add(1);
        id
    }
    /// The number the next photo gets ([`Catalog::alloc_photo_id`]): no photo ever had it or one above it.
    pub fn next_photo_id(&self) -> PhotoId {
        PhotoId(self.next_photo.max(1))
    }
    pub fn next_album_id(&self) -> AlbumId {
        AlbumId(self.next_album.max(1))
    }
    pub fn alloc_album_id(&mut self) -> AlbumId {
        let id = AlbumId(self.next_album.max(1));
        self.next_album = id.0.saturating_add(1);
        id
    }
    pub fn alloc_stack_id(&mut self) -> StackId {
        let id = StackId(self.next_stack.max(1));
        self.next_stack = id.0.saturating_add(1);
        id
    }

    // ---- reads

    /// Prepare an intent operation from the current state, to be applied and
    /// journaled *in the same Batch record* as the metadata edit. The caller
    /// serializes preparation with other catalog changes.
    pub fn queue_xmp(&self, id: PhotoId) -> Result<Op> {
        self.photo(id).ok_or(CatalogError::NoPhoto(id))?;
        let expected = self.xmp_intents.get(&id).copied();
        let version =
            expected.map_or(0, |v| v.version).checked_add(1).ok_or_else(|| CatalogError::Invalid("XMP intent generation exhausted".into()))?;
        Ok(Op::SetXmpIntent { id, expected, value: Some(XmpIntent { version, pending: true }) })
    }

    /// A successful mirror write can clear only the precise pending generation
    /// that it wrote. Repeating or delivering an old receipt is harmless.
    pub fn ack_xmp(id: PhotoId, version: u64) -> Op {
        Op::SetXmpIntent { id, expected: Some(XmpIntent { version, pending: true }), value: Some(XmpIntent { version, pending: false }) }
    }

    /// Restoring metadata is not an instruction to publish historical sidecar
    /// writes. Keep the greatest generation of either state as a clean tombstone
    /// in the restored snapshot, so no prior receipt can match a future request.
    pub(crate) fn retire_xmp_for_restore(&mut self, current: &Catalog) {
        if self.xmp_intents.is_empty() && current.xmp_intents.is_empty() {
            return;
        }
        let intents = Arc::make_mut(&mut self.xmp_intents);
        for intent in intents.values_mut() {
            intent.pending = false;
        }
        for (id, old) in current.xmp_intents.iter() {
            let intent = intents.entry(*id).or_insert(XmpIntent { version: old.version, pending: false });
            intent.version = intent.version.max(old.version);
        }
    }

    pub fn xmp_pending(&self, id: PhotoId) -> Option<u64> {
        self.xmp_intents.get(&id).filter(|v| v.pending).map(|v| v.version)
    }

    /// Raw outbox entries are library-local. A worker must resolve each photo
    /// against the current catalog and refuse vanished, virtual or moved targets.
    pub fn pending_xmp(&self) -> impl Iterator<Item = (PhotoId, u64)> + '_ {
        self.xmp_intents.iter().filter(|(_, v)| v.pending).map(|(id, v)| (*id, v.version))
    }

    pub fn photo(&self, id: PhotoId) -> Option<&Arc<Photo>> {
        self.photos.get(&id)
    }
    pub fn photos(&self) -> impl Iterator<Item = &Arc<Photo>> {
        self.photos.values()
    }
    /// The photos after `after` (all of them for `None`), in id order: what a walk over the library in steps
    /// picks up where it stopped, without a pass over the ones it has been through.
    pub fn photos_after(&self, after: Option<PhotoId>) -> impl Iterator<Item = &Arc<Photo>> {
        use std::ops::Bound::{Excluded, Unbounded};
        let start = after.map_or(Unbounded, Excluded);
        self.photos.range((start, Unbounded)).map(|(_, p)| p)
    }
    /// Newest ids first, bounded caller-side walks that never enumerate deleted ids.
    pub fn photos_before(&self, before: Option<PhotoId>) -> impl Iterator<Item = &Arc<Photo>> {
        use std::ops::Bound::{Excluded, Unbounded};
        let end = before.map_or(Unbounded, Excluded);
        self.photos.range((Unbounded, end)).rev().map(|(_, p)| p)
    }
    pub fn len(&self) -> usize {
        self.photos.len()
    }
    pub fn is_empty(&self) -> bool {
        self.photos.is_empty()
    }
    pub fn album(&self, id: AlbumId) -> Option<&Album> {
        self.albums.get(&id)
    }
    pub fn albums(&self) -> impl Iterator<Item = &Album> {
        self.albums.values()
    }
    /// The albums and folders directly inside `parent` (`None`: the top level), in the order the
    /// sidebar lists them: by their place if the user ordered them, folders and albums mixed as
    /// they were put; those without a place after, folders first, by name.
    pub fn album_children(&self, parent: Option<AlbumId>) -> Vec<&Album> {
        let mut kids: Vec<&Album> = self.albums.values().filter(|a| a.parent == parent).collect();
        kids.sort_by_cached_key(|a| album_order_key(a));
        kids
    }
    /// [`Self::album_children`] of every folder (and of the top level, under `None`) in one pass:
    /// what a tree view that draws all of them wants each frame.
    pub fn album_children_by_parent(&self) -> std::collections::HashMap<Option<AlbumId>, Vec<&Album>> {
        let mut map: std::collections::HashMap<Option<AlbumId>, Vec<&Album>> = std::collections::HashMap::new();
        for a in self.albums.values() {
            map.entry(a.parent).or_default().push(a);
        }
        map.values_mut().for_each(|kids| kids.sort_by_cached_key(|a| album_order_key(a)));
        map
    }
    /// Whether anything inside `parent` has a place of its own (the folder is ordered by hand).
    pub fn album_children_are_ordered(&self, parent: Option<AlbumId>) -> bool {
        self.albums.values().any(|a| a.parent == parent && a.order.is_some())
    }
    /// The Quick Collection, once something was added to it.
    pub fn quick_collection(&self) -> Option<AlbumId> {
        self.albums.values().find(|a| a.quick).map(|a| a.id)
    }

    /// Albums (regular and smart) that contain the photo.
    pub fn albums_of(&self, id: PhotoId) -> Vec<AlbumId> {
        let Some(p) = self.photos.get(&id) else { return Vec::new() };
        self.albums.values().filter(|a| self.album_contains(a.id, p)).map(|a| a.id).collect()
    }

    /// Whether album `id` contains `p` (a smart album evaluates its rules; deleted photos are in
    /// no smart album).
    pub fn album_contains(&self, id: AlbumId, p: &Photo) -> bool {
        match self.albums.get(&id) {
            Some(Album { smart: Some(rules), .. }) => match self.plans().get(&id) {
                Some(plan) => self.smart_album_has(id, rules, plan, p),
                None => self.smart_album_has(id, rules, &rules.prepare_one(self).of_an_album(), p),
            },
            // (a photo is in the albums its companion is in: the album may be older than the pair)
            Some(a) => self.album_lists(a.id, p.id) || self.companions(p.id).iter().any(|c| self.album_lists(a.id, *c)),
            None => false,
        }
    }

    /// What the search texts of the smart albums ask for.
    pub(crate) fn smart_searches(&self) -> impl Iterator<Item = search::Node> {
        self.albums.values().filter_map(|a| a.smart.as_ref()).filter(|f| !f.text.is_empty()).map(|f| f.search())
    }

    /// Every smart album's [`Filter::prepare_one`], worked out once for the albums as they are
    /// (so a photo asked about does not prepare the album's rules again).
    fn plans(&self) -> &std::collections::HashMap<AlbumId, query::Prepared> {
        self.plans.plans.get_or_init(|| {
            self.albums.values().filter_map(|a| a.smart.as_ref().map(|rules| (a.id, rules.prepare_one(self).of_an_album()))).collect()
        })
    }

    /// Whether rules must be tested as written, not cheapest first ([`Filter::prepare`]): some smart
    /// album tests itself (a saved or damaged catalog; the app refuses to make one), or a chain of
    /// smart albums testing smart albums is as long as [`rules::MAX_ALBUM_DEPTH`], where the
    /// innermost hold nothing. There an answer can depend on which album was asked first (the
    /// answers memo keeps what was worked out under the cut), so reordering could change who
    /// matches. Worked out once for the albums as they are.
    pub(crate) fn keeps_written_order(&self) -> bool {
        *self.plans.guard.get_or_init(|| {
            self.albums.values().any(|a| a.smart.is_some() && self.album_reaches(a.id, a.id)) || self.longest_chain() >= rules::MAX_ALBUM_DEPTH
        })
    }

    /// The most smart albums one smart album leads through, itself included, by the smart albums
    /// its rules and album filter test. Only asked of albums that lead back to none.
    fn longest_chain(&self) -> usize {
        let tests = |id: &AlbumId| -> Vec<AlbumId> {
            let tested = self.albums.get(id).and_then(|a| a.smart.as_deref()).map(Filter::albums_tested).unwrap_or_default();
            tested.into_iter().filter(|t| self.albums.get(t).is_some_and(|a| a.smart.is_some())).collect()
        };
        let mut chain: std::collections::HashMap<AlbumId, usize> = std::collections::HashMap::new();
        for root in self.albums.values().filter(|a| a.smart.is_some()).map(|a| a.id) {
            let mut stack = vec![root];
            while let Some(a) = stack.last().copied() {
                if chain.contains_key(&a) {
                    stack.pop();
                    continue;
                }
                let kids = tests(&a);
                let pending: Vec<AlbumId> = kids.iter().copied().filter(|k| !chain.contains_key(k)).collect();
                if pending.is_empty() {
                    chain.insert(a, 1 + kids.iter().filter_map(|k| chain.get(k)).copied().max().unwrap_or(0));
                    stack.pop();
                } else {
                    stack.extend(pending);
                }
            }
        }
        chain.values().copied().max().unwrap_or(0)
    }

    /// Whether smart album `id` with `rules` (as [`Filter::prepare`]d) holds `p`.
    fn smart_album_has(&self, id: AlbumId, rules: &Filter, prepared: &query::Prepared, p: &Photo) -> bool {
        // an album on a loop holds nothing, whoever asks (see `album_on_a_loop`); beyond that, a
        // smart album testing smart albums can't recurse without end (the guard)
        !p.deleted && !self.looping().contains(&id) && rules::smart_album_holds(id, p.id, || rules.matches_in(p, self, prepared))
    }

    /// Whether album `id` is on a loop: a smart album that includes itself, directly or through
    /// the smart albums it tests. Such an album holds no photos ([`Self::album_photos`],
    /// [`Self::album_count`], [`Self::album_contains`] and the grid all agree), until its rules or
    /// those of an album on the loop change. An album that only tests a looping album is not on
    /// the loop: it is worked out as usual, seeing the looping album as empty.
    pub fn album_on_a_loop(&self, id: AlbumId) -> bool {
        self.looping().contains(&id)
    }

    /// For an album on a loop, an album it tests that leads back to it: the one to name when
    /// saying why it is empty (itself when it tests itself and nothing else on the loop). `None`
    /// for an album that is not on a loop.
    pub fn album_loops_through(&self, id: AlbumId) -> Option<AlbumId> {
        if !self.album_on_a_loop(id) {
            return None;
        }
        let tested = self.albums.get(&id)?.smart.as_deref()?.albums_tested();
        tested
            .iter()
            .copied()
            .find(|b| *b != id && self.album_on_a_loop(*b) && self.album_reaches(*b, id))
            .or_else(|| tested.contains(&id).then_some(id))
    }

    /// Whether smart album `from` tests `to`, directly or through the smart albums it tests (the
    /// rules of `from` would then change when those of `to` do). Loops in saved rules end the
    /// search, they don't repeat it.
    pub fn album_reaches(&self, from: AlbumId, to: AlbumId) -> bool {
        let mut seen: std::collections::HashSet<AlbumId> = std::collections::HashSet::new();
        let mut next = vec![from];
        while let Some(a) = next.pop() {
            if !seen.insert(a) {
                continue;
            }
            let tested = self.albums.get(&a).and_then(|al| al.smart.as_deref()).map(Filter::albums_tested).unwrap_or_default();
            if tested.contains(&to) {
                return true;
            }
            next.extend(tested);
        }
        false
    }

    /// What is wrong with a saved smart album's rules now (`RuleSet::check`, after
    /// `RuleSet::upgrade`): typically a rule testing an album that has since been deleted. Empty
    /// for a sound smart album, a plain album or no album.
    pub fn smart_album_problems(&self, id: AlbumId) -> Vec<rules::Problem> {
        let Some(filter) = self.albums.get(&id).and_then(|a| a.smart.as_deref()) else { return Vec::new() };
        let mut out: Vec<rules::Problem> = self.album_filter_problem(filter, Some(id)).into_iter().collect();
        if let Some(mut rules) = filter.rule_set.clone() {
            rules.upgrade();
            out.extend(rules.check_for(self, Some(id)));
        }
        out
    }

    /// What is wrong with `filter`'s own album field (not its rules): it names an album that is
    /// gone (a view of an album, saved as a smart album, after that album was deleted), or, for
    /// smart album `owner`, itself or an album that leads back to it.
    pub fn album_filter_problem(&self, filter: &Filter, owner: Option<AlbumId>) -> Option<rules::Problem> {
        let a = filter.album?;
        let problem = |issue, message| rules::Problem { path: Vec::new(), field: Some("album".into()), issue, message };
        if !self.albums.contains_key(&a) {
            return Some(problem(rules::Issue::NoSuchAlbum, format!("its album filter names album {}, which is gone", a.0)));
        }
        let owner = owner?;
        (a == owner || self.album_reaches(a, owner))
            .then(|| problem(rules::Issue::AlbumLoop, format!("its album filter (album {}) would make this album include itself", a.0)))
    }

    /// The photos of an album: the stored list, or a smart album's current matches (id order).
    pub fn album_photos(&self, id: AlbumId) -> Vec<PhotoId> {
        match self.albums.get(&id) {
            Some(Album { smart: Some(rules), .. }) => match self.sift_albums(&[id]) {
                Some(rows) => rows.iter().flat_map(columns::Rows::iter).filter_map(|row| self.columns().id_at(row)).collect(),
                None => {
                    let prepared = rules.prepare(self).of_an_album();
                    self.photos.values().filter(|p| self.smart_album_has(id, rules, &prepared, p)).map(|p| p.id).collect()
                }
            },
            Some(a) => a.photos.clone(),
            None => Vec::new(),
        }
    }

    /// Number of photos shown for an album in the sources list (excludes deleted photos).
    pub fn album_count(&self, id: AlbumId) -> usize {
        match self.albums.get(&id) {
            Some(Album { smart: Some(_), .. }) => match self.sift_albums(&[id]) {
                Some(rows) => rows.iter().map(columns::Rows::count).sum(),
                None => self.album_photos(id).len(),
            },
            Some(a) => {
                let columns = self.columns();
                let mut rows: Vec<usize> = a.photos.iter().filter_map(|p| columns.row_of(*p)).filter(|row| columns.shows(*row)).collect();
                if rows.iter().any(|row| columns.lead_of(*row) != *row) {
                    rows.iter_mut().for_each(|row| *row = columns.lead_of(*row));
                    rows.sort_unstable();
                    rows.dedup();
                }
                rows.len()
            }
            None => 0,
        }
    }

    /// Smart-album rules must not reference another smart album (no recursion) or deleted photos.
    fn validate_rules(&self, rules: &Filter) -> Result<()> {
        if rules.source_import.is_some() {
            return Err(CatalogError::Invalid("a view-only import constraint must be saved as an explicit receipt membership".into()));
        }
        if rules.deleted {
            return Err(CatalogError::Invalid("smart album rules can't select deleted photos".into()));
        }
        if let Some(a) = rules.album
            && self.albums.get(&a).is_some_and(Album::is_smart)
        {
            return Err(CatalogError::Invalid("smart album rules can't reference another smart album".into()));
        }
        Ok(())
    }

    /// The name of a colour label: its custom name, else the colour (`Red`).
    pub fn label_name(&self, l: ColorLabel) -> String {
        self.label_names.get(&l).cloned().unwrap_or_else(|| format!("{l:?}"))
    }
    /// A listed keyword's attributes (any case), `None` when it isn't listed.
    pub fn keyword_info(&self, path: &str) -> Option<&keywords::KeywordInfo> {
        self.keyword_list.get(&keywords::clean(path).to_lowercase()).map(|k| &k.info)
    }
    /// How the keyword list spells a listed keyword (any case), `None` when it isn't listed.
    pub fn listed_path(&self, path: &str) -> Option<&str> {
        self.keyword_list.get(&keywords::clean(path).to_lowercase()).map(|k| k.path.as_str())
    }
    /// The keyword list: keywords listed on their own or given attributes, by path.
    pub fn listed_keywords(&self) -> impl Iterator<Item = &keywords::ListedKeyword> {
        self.keyword_list.values()
    }
    /// The custom name of a colour label, if any.
    pub fn custom_label_name(&self, l: ColorLabel) -> Option<&str> {
        self.label_names.get(&l).map(String::as_str)
    }
    /// The label a name stands for: a custom name first, then a colour's own name, then the name
    /// Lightroom's default label set gives it in another language (any case).
    pub fn label_from_name(&self, name: &str) -> Option<ColorLabel> {
        let name = name.trim();
        // any case, accents included (Été / été), as rules compare names
        let name_lower = name.to_lowercase();
        self.label_names
            .iter()
            .find(|(_, n)| n.trim().to_lowercase() == name_lower)
            .map(|(l, _)| *l)
            .or_else(|| ColorLabel::parse(name))
            .or_else(|| LIGHTROOM_LABEL_NAMES.iter().find(|(n, _)| n.to_lowercase() == name_lower).map(|(_, l)| *l))
    }

    // ---- writes

    /// Freeze a pre-v15 library's global denoiser before writing its upgraded snapshot.
    fn pin_legacy_denoise(&mut self, resolve: impl FnOnce() -> Result<DenoiseModelPin>) -> Result<()> {
        let needs_pin = |settings: &DevelopSettings| settings.enhance.needs_denoise_model();
        let mut photos = self.photos.values_mut().filter(|photo| photo.settings_holders().any(|s| needs_pin(s)));
        let Some(first) = photos.next() else { return Ok(()) };
        let pin = resolve()?;
        for p in std::iter::once(first).chain(photos) {
            self.stamps.mark(p.id);
            let p = Arc::make_mut(p);
            self.index.text_moved(p.id, p);
            let at_baseline = p.local_baseline.is_some_and(|b| b == p.fingerprint());
            for settings in p.settings_holders_mut().filter(|s| needs_pin(s)) {
                Arc::make_mut(settings).enhance.denoise_model = Some(pin.clone());
                *settings = shared::settings(settings.clone());
            }
            if at_baseline {
                p.set_local_baseline();
            }
        }
        Ok(())
    }

    fn photo_mut(&mut self, id: PhotoId) -> Result<&mut Photo> {
        self.touch(id);
        let p = self.photos.get_mut(&id).map(Arc::make_mut).ok_or(CatalogError::NoPhoto(id))?;
        // (`Arc::make_mut` copies a photo others hold: the text kept for it goes with the copy)
        self.index.text_moved(id, p);
        Ok(p)
    }

    /// The op being applied changes photo `id` (or adds or removes it).
    fn touch(&mut self, id: PhotoId) {
        self.stamps.mark(id);
        self.kept.touched(id);
        self.note_touched(id);
    }

    /// Remember photo `id` as one the op being applied may have changed the matches of.
    fn note_touched(&mut self, id: PhotoId) {
        // (the revision the op will make: `apply` counts up once it is done)
        self.changes.photos.push(self.revision.saturating_add(1), id, self.changes.now);
    }

    /// The op being applied puts `ids` in a stack or an album, takes them out or moves them there (`changes.now` says
    /// which): it changes no fact of theirs, but where they show and what they match.
    fn touch_members(&mut self, ids: impl IntoIterator<Item = PhotoId>) {
        let made = self.revision.saturating_add(1);
        for id in ids {
            self.changes.groups.push(made, id, self.changes.now);
        }
    }

    /// Album `a` comes or goes: its photos start or stop matching an Album rule. A smart album's photos are not named, and
    /// what tests it may match any of them.
    fn touch_album(&mut self, a: &Album) {
        if a.is_smart() {
            self.changes.marks.broad = self.revision.saturating_add(1);
        } else {
            self.touch_album_members(&a.photos);
        }
    }

    /// [`Self::touch_members`] for an album's photos, unless they are too many to name.
    fn touch_album_members(&mut self, ids: &[PhotoId]) {
        if ids.len() > MAX_MEMBERS_TOUCHED {
            self.changes.marks.broad = self.revision.saturating_add(1);
        } else {
            self.touch_members(ids.iter().copied());
        }
    }

    /// What the ops since `revision` changed, taken together ([`Aspects::NONE`] when there were none): of their photos,
    /// and of the stacks, albums, folders and lists beside them. `None` when that is not known
    /// ([`Catalog::touched_since`]). A tally of the library that reads only other things is still right.
    pub fn aspects_since(&self, revision: u64) -> Option<Aspects> {
        self.remembers(revision).then(|| self.known_aspects_since(revision))
    }

    /// [`Catalog::aspects_since`] for what is counted from the photos alone, or from the photos and the lists beside
    /// them (the keyword list, the folders' names): it stays known when an op changed what photos may match without
    /// naming them (a smart album's rules, a synonym), which changes nothing such a tally reads. `None` when what
    /// changed of the photos themselves is not known: too long ago, or the catalog was set from outside.
    pub fn photo_aspects_since(&self, revision: u64) -> Option<Aspects> {
        self.remembers_photos(revision).then(|| self.known_aspects_since(revision))
    }

    fn known_aspects_since(&self, revision: u64) -> Aspects {
        let changes = &self.changes;
        changes.photos.aspects_since(revision).with(changes.groups.aspects_since(revision)).with(changes.marks.aspects_since(revision))
    }

    /// Whether every change since the catalog was at `revision` is remembered photo by photo.
    fn remembers(&self, revision: u64) -> bool {
        self.remembers_photos(revision) && self.remembers_groups(revision)
    }

    /// Whether every change to a photo since the catalog was at `revision` is remembered.
    fn remembers_photos(&self, revision: u64) -> bool {
        self.changes.seen == self.revision && revision <= self.revision && revision >= self.changes.photos.floor
    }

    /// Whether the photos whose stack, albums or matches the ops since `revision` changed are all remembered.
    fn remembers_groups(&self, revision: u64) -> bool {
        revision >= self.changes.groups.floor && revision >= self.changes.marks.broad
    }

    /// The photos changed, added, removed, or put in or taken out of a stack or an album since the catalog was at
    /// `revision`, each once, in id order. `None` when that is not known: an op since then may have changed what any
    /// photo matches (a smart album's rules), or it was too long ago. Then anything may have changed.
    pub fn touched_since(&self, revision: u64) -> Option<Vec<PhotoId>> {
        self.remembers(revision).then(|| self.touched_after(revision, Aspects::ALL))
    }

    /// The photos themselves touched since `revision`, including changes with no tally aspect.
    /// Album/stack membership and broad changes to what photos match do not touch their own records.
    /// As with the other photo-delta methods, `None` means the actual photo history is unknown;
    /// a changed companion also names its current lead when pairing is known.
    pub fn photos_touched_since(&self, revision: u64) -> Option<Vec<PhotoId>> {
        self.remembers_photos(revision).then(|| self.with_touched_leads(self.changes.photos.since(revision).map(|(_, id, _)| *id).collect()))
    }

    /// The photos whose `reads` (what a tally or a list reads of them) changed since the catalog was at `revision`,
    /// added and removed photos included, each once, in id order; ops that change no photo of their own (the keyword
    /// list, a folder's label) and other things of a photo (a rating, a slider) aside. `None` when that is not known:
    /// too long ago, the catalog was set from outside (a library loaded), or `reads` has [`Aspects::STACK`] or
    /// [`Aspects::ALBUM`] and an op since then changed those without naming the photos.
    pub fn photos_changed_since(&self, revision: u64, reads: Aspects) -> Option<Vec<PhotoId>> {
        // (every op that changes a photo says which, in `photo_mut` or as it adds or removes it)
        let groups = reads.any_of(Aspects::STACK.with(Aspects::ALBUM));
        (self.remembers_photos(revision) && (!groups || self.remembers_groups(revision))).then(|| self.touched_after(revision, reads))
    }

    /// The photos a list has to ask again after the ops since `revision`, when what it asks and sorts by reads `reads`
    /// ([`Filter::reads`], [`Sort::reads`]): those of which one of these changed, each once, in id order. The others
    /// match as before and stand where they stood. `None`: any may match differently now (it reads albums, colour labels'
    /// names or the keyword list, and those changed for photos nobody named), or it was too long ago.
    pub fn photos_to_ask_since(&self, revision: u64, reads: Aspects) -> Option<Vec<PhotoId>> {
        let lists = Aspects::ALBUM.with(Aspects::LABEL_NAME).with(Aspects::KEYWORD_LIST);
        let groups = Aspects::ALBUM.with(Aspects::STACK);
        let known = self.remembers_photos(revision)
            && (!reads.any_of(lists) || revision >= self.changes.marks.broad)
            && (!reads.any_of(groups) || revision >= self.changes.groups.floor);
        known.then(|| self.touched_after(revision, reads))
    }

    fn touched_after(&self, revision: u64, reads: Aspects) -> Vec<PhotoId> {
        let changes = &self.changes;
        let ids = changes
            .photos
            .since(revision)
            .chain(changes.groups.since(revision))
            .filter(|(_, _, a)| reads == Aspects::ALL || a.any_of(reads))
            .map(|(_, id, _)| *id)
            .collect();
        self.with_touched_leads(ids)
    }

    fn with_touched_leads(&self, mut ids: Vec<PhotoId>) -> Vec<PhotoId> {
        // (what a companion is says something of the photo that is shown for it)
        let raws: Vec<PhotoId> = ids.iter().filter_map(|id| self.kept.raw_of(*id)).collect();
        ids.extend(raws);
        ids.sort_unstable();
        ids.dedup();
        ids
    }
    fn album_mut(&mut self, id: AlbumId) -> Result<&mut Album> {
        self.albums.get_mut(&id).ok_or(CatalogError::NoAlbum(id))
    }

    pub fn last_cull_receipt(&self) -> Option<&cull_receipt::CullReceipt> {
        self.last_cull_receipt.as_deref()
    }

    /// Do not queue an explicit clear (and force a format migration) when absent.
    pub fn cull_receipt_clear_op(&self) -> Option<Op> {
        self.last_cull_receipt.as_ref().map(|_| Op::SetCullReceipt { receipt: None })
    }

    pub(crate) fn retire_cull_receipt(&mut self) {
        self.last_cull_receipt = None;
    }

    pub(crate) fn validate_snapshot_receipt(&mut self, seq: u64) -> bool {
        if self.last_cull_receipt().is_some_and(|r| r.decision_sequence > seq || !r.matches_marks(self, true)) {
            self.retire_cull_receipt();
            true
        } else {
            false
        }
    }

    /// Apply an op; returns its inverse. On error the catalog is as it was, the revision included, and nothing is
    /// remembered of the op in what the latest ops touched. The one exception is a batch that fails and cannot be rolled
    /// back whole: it is [`CatalogError::PartlyApplied`], the catalog did change (the revision advances and anything may
    /// be taken to have changed), and the caller must record the op.
    pub fn apply(&mut self, op: Op) -> Result<Op> {
        if cull_receipt::contains(&op) && !matches!(op, Op::SetCullReceipt { receipt: None }) {
            return Err(CatalogError::Invalid("Cull receipts require a combined exact marks decision".into()));
        }
        self.apply_checked(op)
    }

    /// Apply exact physical marks and a terminal system receipt together,
    /// only after pre-state, action, exact ops and proposed journal sequence
    /// validate. No standalone receipt staging or generic user history.
    /// The caller must supply the actual prospective journal sequence.
    pub fn apply_cull_decision(&mut self, op: Op, expected_sequence: u64) -> Result<Op> {
        cull_receipt::validate_record(&op, expected_sequence)?;
        if cull_receipt::decision_in(&op)?.is_none() {
            return Err(CatalogError::Invalid("Missing Cull decision receipt".into()));
        }
        self.apply_checked(op)
    }

    fn apply_checked(&mut self, op: Op) -> Result<Op> {
        validate_lightroom_adoption(&op)?;
        // Receipt metadata is not a generic inverse. Extract and validate at
        // the top-level boundary; inner rollback cannot restore authority.
        let receipt = cull_receipt::decision_in(&op)?;
        if let Some(r) = receipt {
            r.validate()?;
        }
        let receipt = receipt.cloned();
        let mut clear = !cull_receipt::benign(&op);
        if matches!(op, Op::SetCullReceipt { receipt: None }) {
            self.last_cull_receipt = None;
            return Ok(Op::Batch { ops: Vec::new() });
        }
        if let Some(r) = &receipt {
            let Op::Batch { ops } = &op else {
                return Err(CatalogError::Invalid("Missing Cull decision batch".into()));
            };
            let Some((_, prior)) = ops.split_last() else {
                return Err(CatalogError::Invalid("Missing Cull decision ops".into()));
            };
            r.validate_decision(self, prior)?;
            clear = true;
        }

        if self.changes.seen != self.revision {
            // the revision was set from outside: what is remembered is of another past
            self.changes = Changes::from(self.revision);
        }
        let marks = self.changes.marks;
        let before = self.revision;
        let mut revoke = self.transfer_revocations(&op);
        let had_lightroom_authority = self.lightroom_identity.has_positive_bindings() || has_lightroom_identity_op(&op);
        let mut inv = match self.apply_inner(op) {
            Ok(inv) => inv,
            Err(cause) => {
                let made = self.revision.saturating_add(1);
                let mut left = std::mem::take(&mut self.changes.leftover);
                if left.is_empty() {
                    // (everything the failed op, or the rollback of a batch, noted was made for the revision it
                    // would have made)
                    self.changes.photos.take_back(made);
                    self.changes.groups.take_back(made);
                    self.changes.marks = marks;
                    return Err(cause);
                }
                // (a batch the rollback of which failed changed something and says not what: it makes a revision, so
                // what is kept for the one before is dropped, and anything may have changed, as after an op of a
                // wider reach)
                // The whole partially applied forward op is journaled, so this
                // conservative retirement repeats on replay. A fully reverted
                // batch returned above without changing any transfer authority.
                self.expand_transfer_revocations(&mut revoke);
                self.retire_transfer_ids(&revoke);
                for op in &mut left {
                    strip_transfer_inverse(op, &revoke);
                }
                self.changes = Changes::from(made);
                self.revision = made;
                self.index.keywords_changed();
                self.retire_cull_receipt();
                if had_lightroom_authority || self.lightroom_identity.has_positive_bindings() {
                    self.retire_lightroom_identity();
                    left.iter_mut().for_each(strip_lightroom_inverse);
                }
                return Err(CatalogError::PartlyApplied { cause: Box::new(cause), remaining: Box::new(Op::Batch { ops: left }) });
            }
        };
        // Only at the successful outer transaction boundary. Inner inverse
        // rollback must retain evidence, while user pointer/content Undo cannot
        // prove that an original publication physically returned.
        self.expand_transfer_revocations(&mut revoke);
        self.retire_transfer_ids(&revoke);
        if !revoke.is_empty() {
            strip_transfer_inverse(&mut inv, &revoke);
        }
        let decorated = receipt.is_some();
        if clear {
            self.last_cull_receipt = receipt.map(Box::new);
        }
        self.revision += 1;
        self.changes.seen = self.revision;
        if self.photo_aspects_since(before).is_none_or(|a| a.any_of(Aspects::KEYWORDS.with(Aspects::PRESENCE).with(Aspects::KEYWORD_LIST))) {
            self.index.keywords_changed();
        }
        Ok(if decorated { cull_receipt::flags_only_inverse(inv) } else { inv })
    }

    /// [`Self::apply`] for a new edit (not an undo, a redo or the replay of a saved log, which bring
    /// back what was): refused when it would put a smart album on a loop, one that includes itself
    /// through the albums it tests. THE place that rule is kept, whichever command, importer or
    /// task makes the edit, alone or in a batch. A library that already holds a loop still opens,
    /// and an edit that puts no album on one it was not on goes through, also to an album on a loop.
    ///
    /// The check is made on what the edit would do to the albums, before it is done: a refused
    /// edit never touched the library, so there is nothing to take back.
    ///
    /// Refused, too, when a number in it isn't one: it could be saved, but the library not read again.
    pub fn apply_new(&mut self, op: Op) -> Result<Op> {
        // An outbox inverse belongs only to rollback of an *uncommitted* system
        // transaction. Putting it in user history could rewind the generation,
        // allowing a late receipt to acknowledge a different edit (ABA).
        fn has_xmp_intent(op: &Op) -> bool {
            match op {
                Op::SetXmpIntent { .. } => true,
                Op::Batch { ops } => ops.iter().any(has_xmp_intent),
                _ => false,
            }
        }
        if cull_receipt::contains(&op) {
            return Err(CatalogError::Invalid("Cull receipts are system operations, not user undo history".into()));
        }
        if has_lightroom_adoption(&op) {
            return Err(CatalogError::Invalid("Lightroom identity adoption is a system operation".into()));
        }
        if has_xmp_intent(&op) {
            return Err(CatalogError::Invalid("XMP intents are system operations, not user undo history".into()));
        }
        if shared::has_no_number(&op) {
            return Err(CatalogError::Invalid("a number in this change isn't one, so nothing was changed".into()));
        }
        if let Some((id, name)) = self.would_put_on_a_loop(&op) {
            return Err(CatalogError::Invalid(format!(
                "smart album “{name}” (album {}) would include itself: its rules lead back to it through the albums they test",
                id.0
            )));
        }
        self.apply(op)
    }

    /// The album `op` would newly put on a loop, as its id and name: the album the op is about
    /// when that is one of them. `None` when it makes none (or changes no album's rules).
    fn would_put_on_a_loop(&self, op: &Op) -> Option<(AlbumId, String)> {
        if !changes_what_albums_test(op) {
            return None;
        }
        let mut graph = AlbumGraph::of(self.albums.values());
        let now = graph.on_a_loop();
        let mut edited = Vec::new();
        foresee(&mut graph, op, &mut edited);
        let then = graph.on_a_loop();
        let name_of = |id: AlbumId| self.albums.get(&id).map(|a| a.name.clone()).unwrap_or_default();
        let new_edited = edited.iter().find(|(id, _)| then.contains(id) && !now.contains(id));
        match new_edited {
            Some((id, name)) => Some((*id, name.map_or_else(|| name_of(*id), str::to_string))),
            // an album the edit is not about (it tests one that now leads back to it)
            None => then.difference(&now).next().map(|id| (*id, name_of(*id))),
        }
    }

    fn apply_inner(&mut self, op: Op) -> Result<Op> {
        // a photo that comes, goes, is deleted or restored, is imported from Local or gets other content can change
        // whether the photos with its content have the same content as another one (`index::content_key`), when
        // anything asks
        let photo = match &op {
            Op::AddPhoto { photo } => Some(photo.id),
            Op::RemovePhoto { id }
            | Op::SetDeleted { id, .. }
            | Op::SetLocal { id, .. }
            | Op::SetContent { id, .. }
            | Op::SetFileFacts { id, .. } => Some(*id),
            _ => None,
        }
        .filter(|_| self.follows_contents());
        let albums = matches!(op, Op::AddAlbum { .. } | Op::RemoveAlbum { .. } | Op::SetAlbumRules { .. });
        let before = photo.and_then(|id| self.content_of(id));
        let done = self.apply_op(op);
        // (also when the op failed: one that is refused half way has changed what it says it touched, or nothing)
        match self.kept.settle(&self.photos) {
            Some(paired) => {
                // (another photo's file can be what makes a photo come into view or leave it)
                self.changes.now = Aspects::PRESENCE.with(Aspects::FILE);
                paired.into_iter().for_each(|id| self.note_touched(id));
            }
            None => self.changes.forget(self.revision.saturating_add(1)),
        }
        let inv = done?;
        if let Some(id) = photo {
            let after = self.content_of(id);
            self.content_moved(id, before, after);
        }
        if albums {
            self.index.albums_changed();
        }
        Ok(inv)
    }

    fn apply_op(&mut self, op: Op) -> Result<Op> {
        // An op that changes one photo says which (`photo_mut`, and adding or removing it below); one that changes a
        // stack or an album's photos names those photos. The others say what they change beside the photos, or that
        // they can change what any photo matches. Listed kind by kind, so a new one has to be put on one side.
        let made = self.revision.saturating_add(1);
        match &op {
            // (a photo that comes, goes, or changes what it is to the library counts for every tally; so do the
            // rare kinds whose reach nobody has to think about)
            Op::AddPhoto { photo } => {
                self.changes.now = Aspects::ALL;
                self.touch(photo.id);
            }
            Op::RemovePhoto { id } => {
                self.changes.now = Aspects::ALL;
                self.touch(*id);
            }
            Op::SetDeleted { .. }
            | Op::SetLocal { .. }
            | Op::SetContent { .. }
            | Op::SetEmbeddedLens { .. }
            | Op::SetAsShotWb { .. }
            | Op::SetSourceWb { .. } => self.changes.now = Aspects::ALL,
            Op::SetRating { .. } => self.changes.now = Aspects::RATING,
            Op::SetFlag { .. } => self.changes.now = Aspects::FLAG,
            Op::SetLabel { .. } => self.changes.now = Aspects::LABEL,
            Op::SetMeta { id, meta } => {
                let was = self.photos.get(id).map(|p| &p.meta);
                let mut now = Aspects::META;
                if was.is_none_or(|m| m.keywords != meta.keywords) {
                    now = now.with(Aspects::KEYWORDS);
                }
                if was.is_none_or(|m| !m.same_gear(meta)) {
                    now = now.with(Aspects::GEAR);
                }
                self.changes.now = now;
            }
            Op::SetCaptured { .. } | Op::SetCaptureProvenance { .. } => self.changes.now = Aspects::CAPTURED,
            Op::Relink { kind: Some(_), .. } => self.changes.now = Aspects::ALL,
            Op::SetFile { .. } | Op::Relink { .. } => self.changes.now = Aspects::FILE,
            Op::SetAnalysis { .. } | Op::SetStopHint { .. } => self.changes.now = Aspects::ANALYSIS,
            Op::SetFileFacts { .. } => self.changes.now = Aspects::FILE,
            Op::SetLensChecked { .. }
            | Op::SetDngOrigin { .. }
            | Op::SetSidecarReadProfile { .. }
            | Op::SetXmpIntent { .. }
            | Op::SetCullReceipt { .. }
            | Op::AdoptEmptyLightroomIndex
            | Op::LightroomIdentityDelta { .. } => self.changes.now = Aspects::NONE,
            Op::SetDevelop { .. } | Op::SetVersions { .. } | Op::SetHistory { .. } | Op::PushHistory { .. } | Op::SetHistoryCursor { .. } => {
                self.changes.now = Aspects::DEVELOP
            }
            // (its ops say for themselves, one by one)
            Op::Batch { .. } => {}
            // (the photos whose stack or album it changes are named below, once it is known which)
            Op::AddStack { .. } | Op::RemoveStack { .. } | Op::SetStack { .. } => {
                self.changes.now = Aspects::STACK;
                self.changes.marks.stacks = made;
            }
            Op::AddAlbum { .. }
            | Op::RemoveAlbum { .. }
            | Op::RenameAlbum { .. }
            | Op::MoveAlbum { .. }
            | Op::SetAlbumOrder { .. }
            | Op::SetAlbumPhotos { .. }
            | Op::ChangeAlbumPhotos { .. }
            | Op::SetAlbumPhotoOrder { .. }
            | Op::SetAlbumCover { .. } => {
                self.changes.now = Aspects::ALBUM;
                self.changes.marks.albums = made;
            }
            Op::SetAlbumRules { .. } => (self.changes.marks.albums, self.changes.marks.broad) = (made, made),
            // (a rule can ask for a label by its name)
            Op::SetLabelName { .. } => (self.changes.marks.label_names, self.changes.marks.broad) = (made, made),
            // (when a folder was last looked at: no list and no count reads it)
            Op::SetBrowsed { .. } => {}
            Op::SetFolderRecord { .. } => self.changes.marks.folder_records = made,
            // (photos come into view and leave it, and nobody says which)
            Op::SetLibrarySettings { .. } => self.changes.forget(made),
            // A change to synonyms also affects searches, checked below.
            Op::SetKeyword { .. } => self.changes.marks.keyword_list = made,
        }
        Ok(match op {
            Op::AddPhoto { mut photo } => {
                if self.photos.contains_key(&photo.id) {
                    return Err(CatalogError::Invalid(format!("photo {:?} exists", photo.id)));
                }
                if photo.captured.is_none() && !photo.capture_provenance.is_unknown() {
                    return Err(CatalogError::Invalid("capture evidence requires a date".into()));
                }
                photo.trim_history();
                let id = photo.id;
                self.next_photo = self.next_photo.max(id.0.saturating_add(1));
                shared::photo(&mut photo);
                self.index.file_changed(id, None, file_path(&photo.source));
                self.photos.insert(id, Arc::new(*photo));
                self.index.text_changed(id, self.photos.get(&id).map(|p| &**p));
                Op::RemovePhoto { id }
            }
            Op::RemovePhoto { id } => {
                let p = self.photos.remove(&id).ok_or(CatalogError::NoPhoto(id))?;
                self.index.file_changed(id, file_path(&p.source), None);
                self.index.text_changed(id, None);
                // album membership is restored by the batch the engine builds (see `delete_permanently`)
                Op::AddPhoto { photo: Box::new((*p).clone()) }
            }
            Op::SetRating { id, rating } => {
                if rating > 5 {
                    return Err(CatalogError::Invalid("rating must be 0..=5".into()));
                }
                let p = self.photo_mut(id)?;
                let old = std::mem::replace(&mut p.rating, rating);
                Op::SetRating { id, rating: old }
            }
            Op::SetFlag { id, flag } => {
                let p = self.photo_mut(id)?;
                Op::SetFlag { id, flag: std::mem::replace(&mut p.flag, flag) }
            }
            Op::SetLabel { id, label } => {
                let p = self.photo_mut(id)?;
                Op::SetLabel { id, label: std::mem::replace(&mut p.label, label) }
            }
            Op::SetDevelop { id, settings, label, edited } => {
                let p = self.photo_mut(id)?;
                let old = std::mem::replace(&mut p.develop, shared::settings(settings));
                let old_edit = std::mem::replace(&mut p.edited, edited);
                Op::SetDevelop { id, settings: old, label, edited: old_edit }
            }
            Op::SetMeta { id, meta } => {
                let p = self.photo_mut(id)?;
                let old = std::mem::replace(&mut p.meta, *meta);
                self.index.text_changed(id, self.photos.get(&id).map(|p| &**p));
                Op::SetMeta { id, meta: Box::new(old) }
            }
            Op::SetDeleted { id, deleted } => {
                let p = self.photo_mut(id)?;
                Op::SetDeleted { id, deleted: std::mem::replace(&mut p.deleted, deleted) }
            }
            Op::SetLocal { id, local } => {
                let p = self.photo_mut(id)?;
                Op::SetLocal { id, local: std::mem::replace(&mut p.local, local) }
            }
            Op::SetVersions { id, mut versions } => {
                let p = self.photo_mut(id)?;
                shared::Anchor::new(p.develop.clone()).versions(&mut versions);
                Op::SetVersions { id, versions: std::mem::replace(&mut p.versions, versions) }
            }
            Op::SetHistory { id, mut history } => {
                let p = self.photo_mut(id)?;
                let own = shared::Anchor::new(p.develop.clone());
                history.iter_mut().for_each(|s| own.step(s));
                let old = std::mem::replace(&mut p.history, history);
                let old_cursor = p.history_cursor;
                p.trim_history();
                if p.history_cursor == old_cursor {
                    Op::SetHistory { id, history: old }
                } else {
                    Op::Batch { ops: vec![Op::SetHistory { id, history: old }, Op::SetHistoryCursor { id, cursor: old_cursor }] }
                }
            }
            Op::PushHistory { id, mut step } => {
                let p = self.photo_mut(id)?;
                // a batch naming one photo twice prepares both edits from the same empty History, so its second
                // Import step repeats the first one, and would hold a state the photo no longer had: skip it. That
                // happens right after the batch's first edit, so the cursor is at the newest step, and the photo has
                // moved on from the Import step unless the edit changed nothing, when the newest step holds it too.
                // Any other step is kept, such as an edit an older version let a caller label Import (unmarked),
                // replayed from its journal
                let repeats_import = step.start
                    && p.history_cursor.is_none()
                    && p.history.first().is_some_and(|first| first.start && *first.settings == *step.settings)
                    && (*p.develop != *step.settings || p.history.last().is_some_and(|last| *last.settings == *step.settings));
                if repeats_import {
                    return Ok(Op::SetHistory { id, history: p.history.clone() });
                }
                shared::Anchor::new(p.develop.clone()).step(&mut step);
                let old = p.history.clone();
                let old_cursor = p.history_cursor.take();
                // a new edit made from an earlier step drops the steps after it
                if let Some(c) = old_cursor {
                    p.history.truncate(c.saturating_add(1));
                }
                p.history.push(step);
                let drop = history_overflow(&p.history);
                p.history.drain(drop);
                if old_cursor.is_none() {
                    Op::SetHistory { id, history: old }
                } else {
                    Op::Batch { ops: vec![Op::SetHistory { id, history: old }, Op::SetHistoryCursor { id, cursor: old_cursor }] }
                }
            }
            Op::SetHistoryCursor { id, cursor } => {
                let p = self.photo_mut(id)?;
                Op::SetHistoryCursor { id, cursor: std::mem::replace(&mut p.history_cursor, cursor) }
            }
            Op::AddAlbum { album } => {
                self.plans = PlansMemo::default();
                self.index.forget_loops();
                if self.albums.contains_key(&album.id) {
                    return Err(CatalogError::Invalid(format!("album {:?} exists", album.id)));
                }
                if let Some(parent) = album.parent
                    && !self.albums.get(&parent).is_some_and(|a| a.folder)
                {
                    return Err(CatalogError::Invalid("parent must be an existing folder".into()));
                }
                if let Some(rules) = &album.smart {
                    if album.folder || !album.photos.is_empty() {
                        return Err(CatalogError::Invalid("a smart album holds rules, not photos".into()));
                    }
                    self.validate_rules(rules)?;
                }
                let id = album.id;
                self.next_album = self.next_album.max(id.0.saturating_add(1));
                self.index.album_changed(id, Some(&album.photos));
                self.touch_album(&album);
                self.albums.insert(id, album);
                Op::RemoveAlbum { id }
            }
            Op::RemoveAlbum { id } => {
                self.plans = PlansMemo::default();
                self.index.forget_loops();
                if self.albums.values().any(|a| a.parent == Some(id)) {
                    return Err(CatalogError::Invalid("folder is not empty".into()));
                }
                let a = self.albums.remove(&id).ok_or(CatalogError::NoAlbum(id))?;
                self.index.album_changed(id, None);
                self.touch_album(&a);
                Op::AddAlbum { album: a }
            }
            Op::RenameAlbum { id, name } => {
                let a = self.album_mut(id)?;
                Op::RenameAlbum { id, name: std::mem::replace(&mut a.name, name) }
            }
            Op::MoveAlbum { id, parent } => {
                if let Some(p) = parent {
                    if p == id || !self.albums.get(&p).is_some_and(|a| a.folder) {
                        return Err(CatalogError::Invalid("parent must be another folder".into()));
                    }
                    // no cycles (bounded: a loop elsewhere in a damaged catalog must not hang this)
                    let mut cur = Some(p);
                    let mut steps = 0usize;
                    while let Some(c) = cur {
                        if c == id || steps > self.albums.len() {
                            return Err(CatalogError::Invalid("cannot move a folder into itself".into()));
                        }
                        cur = self.albums.get(&c).and_then(|a| a.parent);
                        steps += 1;
                    }
                }
                let a = self.album_mut(id)?;
                if a.parent == parent {
                    return Ok(Op::MoveAlbum { id, parent });
                }
                // its place belonged to the old neighbours: the undo gives it back with the folder
                let old_order = a.order.take();
                let old_parent = std::mem::replace(&mut a.parent, parent);
                match old_order {
                    Some(_) => Op::Batch { ops: vec![Op::MoveAlbum { id, parent: old_parent }, Op::SetAlbumOrder { id, order: old_order }] },
                    None => Op::MoveAlbum { id, parent: old_parent },
                }
            }
            Op::SetAlbumOrder { id, order } => {
                let a = self.album_mut(id)?;
                Op::SetAlbumOrder { id, order: std::mem::replace(&mut a.order, order) }
            }
            Op::SetAlbumPhotos { id, photos } => {
                // the field, not `album_mut`: the index is updated while the album is borrowed
                let a = self.albums.get_mut(&id).ok_or(CatalogError::NoAlbum(id))?;
                if (a.folder || a.smart.is_some()) && !photos.is_empty() {
                    return Err(CatalogError::Invalid(
                        if a.folder { "folders can't hold photos" } else { "smart albums update automatically" }.into(),
                    ));
                }
                // photos taken out leave the custom order: added again, they go at the end
                let kept: Vec<PhotoId> = {
                    let members: std::collections::HashSet<PhotoId> = photos.iter().copied().collect();
                    a.photo_order.iter().copied().filter(|p| members.contains(p)).collect()
                };
                let old_photos = std::mem::replace(&mut a.photos, photos);
                self.index.album_changed(id, Some(&a.photos));
                let moved = moved_members(&old_photos, &a.photos);
                let old_order = (kept.len() != a.photo_order.len()).then(|| std::mem::replace(&mut a.photo_order, kept));
                self.touch_album_members(&moved);
                match old_order {
                    None => Op::SetAlbumPhotos { id, photos: old_photos },
                    Some(old_order) => {
                        Op::Batch { ops: vec![Op::SetAlbumPhotos { id, photos: old_photos }, Op::SetAlbumPhotoOrder { id, order: old_order }] }
                    }
                }
            }
            Op::ChangeAlbumPhotos { id, out, put } => self.change_album_photos(id, out, put)?,
            Op::SetAlbumPhotoOrder { id, order } => {
                let a = self.album_mut(id)?;
                if (a.folder || a.smart.is_some()) && !order.is_empty() {
                    return Err(CatalogError::Invalid("only regular albums have a custom order".into()));
                }
                let members: std::collections::HashSet<PhotoId> = a.photos.iter().copied().collect();
                let mut seen = std::collections::HashSet::new();
                let order: Vec<PhotoId> = order.into_iter().filter(|p| members.contains(p) && seen.insert(*p)).collect();
                let before = self.album_photo_order(id);
                let old = std::mem::replace(&mut self.album_mut(id)?.photo_order, order);
                self.touch_album_members(&moved_members(&before, &self.album_photo_order(id)));
                Op::SetAlbumPhotoOrder { id, order: old }
            }
            Op::SetAlbumCover { id, cover } => {
                let a = self.album_mut(id)?;
                Op::SetAlbumCover { id, cover: std::mem::replace(&mut a.cover, cover) }
            }
            Op::SetAlbumRules { id, rules } => {
                self.plans = PlansMemo::default();
                self.index.forget_loops();
                self.validate_rules(&rules)?;
                let a = self.album_mut(id)?;
                let Some(old) = a.smart.as_mut() else {
                    return Err(CatalogError::Invalid("not a smart album".into()));
                };
                Op::SetAlbumRules { id, rules: std::mem::replace(old, rules) }
            }
            Op::AddStack { stack } => {
                if self.stacks.contains_key(&stack.id) {
                    return Err(CatalogError::Invalid(format!("stack {:?} exists", stack.id)));
                }
                self.validate_stack(stack.id, &stack.photos)?;
                let id = stack.id;
                self.next_stack = self.next_stack.max(id.0.saturating_add(1));
                self.kept.stack_changed(id, &[], &stack.photos);
                self.touch_members(stack.photos.iter().copied());
                self.stacks.insert(id, stack);
                Op::RemoveStack { id }
            }
            Op::RemoveStack { id } => {
                let s = self.stacks.remove(&id).ok_or(CatalogError::NoStack(id))?;
                self.kept.stack_changed(id, &s.photos, &[]);
                self.touch_members(s.photos.iter().copied());
                Op::AddStack { stack: s }
            }
            Op::SetStack { id, photos, collapsed } => {
                if !self.stacks.contains_key(&id) {
                    return Err(CatalogError::NoStack(id));
                }
                self.validate_stack(id, &photos)?;
                let s = self.stacks.get_mut(&id).ok_or(CatalogError::NoStack(id))?;
                let old_photos = std::mem::replace(&mut s.photos, photos);
                self.kept.stack_changed(id, &old_photos, &s.photos);
                let was_collapsed = std::mem::replace(&mut s.collapsed, collapsed);
                let mut members: Vec<PhotoId> = old_photos.iter().chain(&s.photos).copied().collect();
                members.sort_unstable();
                members.dedup();
                self.touch_members(members);
                Op::SetStack { id, photos: old_photos, collapsed: was_collapsed }
            }
            Op::SetAnalysis { id, analysis } => {
                let p = self.photo_mut(id)?;
                Op::SetAnalysis { id, analysis: std::mem::replace(&mut p.analysis, analysis) }
            }
            Op::SetStopHint { id, hint } => {
                let p = self.photo_mut(id)?;
                Op::SetStopHint { id, hint: std::mem::replace(&mut p.stop_hint, hint) }
            }
            Op::SetFileFacts { id, modified, quick_hash, content_hash } => {
                let p = self.photo_mut(id)?;
                Op::SetFileFacts {
                    id,
                    modified: std::mem::replace(&mut p.modified, modified),
                    quick_hash: std::mem::replace(&mut p.quick_hash, quick_hash),
                    content_hash: std::mem::replace(&mut p.content_hash, content_hash),
                }
            }
            Op::SetCaptured { id, captured } => {
                if let Some(c) = &captured
                    && stacks::iso_seconds(c).is_none()
                {
                    return Err(CatalogError::Invalid(format!("not a date: {c}")));
                }
                let p = self.photo_mut(id)?;
                let changed = p.captured != captured;
                let old = std::mem::replace(&mut p.captured, captured);
                if changed && !p.capture_provenance.is_unknown() {
                    let provenance = std::mem::take(&mut p.capture_provenance);
                    // Old SetCaptured records never assert evidence about a
                    // new date. Undo reinstates the old date and its evidence
                    // in one reversible batch, even for this legacy operation.
                    Op::Batch { ops: vec![Op::SetCaptured { id, captured: old.clone() }, Op::SetCaptureProvenance { id, captured: old, provenance }] }
                } else {
                    Op::SetCaptured { id, captured: old }
                }
            }
            Op::SetCaptureProvenance { id, captured, provenance } => {
                let p = self.photo_mut(id)?;
                if p.captured != captured || (captured.is_none() && !provenance.is_unknown()) {
                    return Err(CatalogError::Invalid("capture evidence must describe the current date".into()));
                }
                let old = std::mem::replace(&mut p.capture_provenance, provenance);
                Op::SetCaptureProvenance { id, captured, provenance: old }
            }
            Op::Relink { id, file_name, source, format, kind } => {
                if let Some(p) = self.photos.get(&id) {
                    self.index.file_changed(id, file_path(&p.source), file_path(&source));
                }
                let p = self.photo_mut(id)?;
                let old_name = std::mem::replace(&mut p.file_name, file_name);
                let old_format = format.map(|f| std::mem::replace(&mut p.format, f));
                let old_kind = kind.map(|k| std::mem::replace(&mut p.kind, k));
                let old =
                    Op::Relink { id, file_name: old_name, source: std::mem::replace(&mut p.source, source), format: old_format, kind: old_kind };
                self.index.text_changed(id, self.photos.get(&id).map(|p| &**p));
                old
            }
            Op::SetContent { id, width, height, file_size, content_hash, preview_only, preview_checked } => {
                let p = self.photo_mut(id)?;
                Op::SetContent {
                    id,
                    width: std::mem::replace(&mut p.width, width),
                    height: std::mem::replace(&mut p.height, height),
                    file_size: std::mem::replace(&mut p.file_size, file_size),
                    content_hash: std::mem::replace(&mut p.content_hash, content_hash),
                    preview_only: std::mem::replace(&mut p.preview_only, preview_only),
                    preview_checked: std::mem::replace(&mut p.preview_checked, preview_checked),
                }
            }
            Op::SetEmbeddedLens { id, lens } => {
                let p = self.photo_mut(id)?;
                Op::SetEmbeddedLens { id, lens: std::mem::replace(&mut p.embedded_lens, lens) }
            }
            Op::SetDngOrigin { id, origin } => {
                let p = self.photo_mut(id)?;
                Op::SetDngOrigin { id, origin: std::mem::replace(&mut p.dng_origin, origin) }
            }
            Op::SetLensChecked { id, checked } => {
                let p = self.photo_mut(id)?;
                Op::SetLensChecked { id, checked: std::mem::replace(&mut p.lens_checked, checked) }
            }
            Op::SetSidecarReadProfile { id, profile } => {
                let p = self.photo_mut(id)?;
                Op::SetSidecarReadProfile { id, profile: std::mem::replace(&mut p.sidecar_read_profile, profile) }
            }
            Op::SetAsShotWb { id, wb } => {
                if wb.is_some_and(|(t, tint)| !(t.is_finite() && tint.is_finite())) {
                    return Err(CatalogError::Invalid("as-shot white balance is not a number".into()));
                }
                let p = self.photo_mut(id)?;
                Op::SetAsShotWb { id, wb: std::mem::replace(&mut p.as_shot_wb, wb) }
            }
            Op::SetSourceWb { id, wb, relative } => {
                if wb.is_some_and(|(t, tint)| !(t.is_finite() && tint.is_finite())) {
                    return Err(CatalogError::Invalid("as-shot white balance is not a number".into()));
                }
                let p = self.photo_mut(id)?;
                Op::SetSourceWb { id, wb: std::mem::replace(&mut p.as_shot_wb, wb), relative: std::mem::replace(&mut p.source_relative_wb, relative) }
            }
            Op::SetFile { id, file_name, source } => {
                if file_name.trim().is_empty() {
                    return Err(CatalogError::Invalid("empty file name".into()));
                }
                if let Some(p) = self.photos.get(&id) {
                    self.index.file_changed(id, file_path(&p.source), file_path(&source));
                }
                let p = self.photo_mut(id)?;
                let old_name = std::mem::replace(&mut p.file_name, file_name);
                let old = Op::SetFile { id, file_name: old_name, source: std::mem::replace(&mut p.source, source) };
                self.index.text_changed(id, self.photos.get(&id).map(|p| &**p));
                old
            }
            Op::SetLabelName { label, name } => {
                let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
                let old = match name {
                    Some(n) => self.label_names.insert(label, n),
                    None => self.label_names.remove(&label),
                };
                Op::SetLabelName { label, name: old }
            }
            Op::SetKeyword { path, info } => {
                let path = keywords::clean(&path);
                if path.is_empty() {
                    return Err(CatalogError::Invalid("keyword names can't be empty".into()));
                }
                let key = path.to_lowercase();
                let before = self.keyword_list.get(&key).map(|k| k.info.synonyms.as_slice()).unwrap_or_default();
                let after = info.as_ref().map(|i| i.synonyms.as_slice()).unwrap_or_default();
                // A search or a smart album can now match different photos
                // without the op directly touching any one of them.
                if before != after {
                    self.changes.marks.broad = made;
                }
                let old = match info {
                    Some(info) => self.keyword_list.insert(key, keywords::ListedKeyword { path: path.clone(), info }),
                    None => self.keyword_list.remove(&key),
                };
                match old {
                    Some(old) => Op::SetKeyword { path: old.path, info: Some(old.info) },
                    None => Op::SetKeyword { path, info: None },
                }
            }
            Op::SetBrowsed { folder, at } => {
                let folder = crate::query::folder_key(&folder);
                let old = match at {
                    Some(t) => self.browsed.insert(folder.clone(), t),
                    None => self.browsed.remove(&folder),
                };
                Op::SetBrowsed { folder, at: old }
            }
            Op::SetFolderRecord { folder, record } => {
                let key = folders::record_key(&folder).ok_or_else(|| CatalogError::Invalid(format!("not a folder: {folder}")))?;
                let old = match record.filter(|r| !r.is_empty()) {
                    Some(r) => self.folder_records.insert(key.clone(), r),
                    None => self.folder_records.remove(&key),
                };
                Op::SetFolderRecord { folder: key, record: old }
            }
            Op::SetLibrarySettings { settings } => {
                if settings.stack_gap_ms > settings::MAX_STACK_GAP_MS {
                    return Err(CatalogError::Invalid("a stack can pause for a minute at most".into()));
                }
                let old = std::mem::replace(&mut self.settings, settings);
                Op::SetLibrarySettings { settings: old }
            }
            // Only apply_checked's prevalidated terminal metadata can reach
            // this internal branch. Validate post-state while rollback still
            // applies; catalog authority is installed only after full success.
            Op::SetCullReceipt { receipt: Some(r) } if r.matches_marks(self, true) => Op::Batch { ops: Vec::new() },
            Op::SetCullReceipt { .. } => return Err(CatalogError::Invalid("Invalid Cull decision poststate".into())),
            Op::AdoptEmptyLightroomIndex => self.apply_empty_lightroom_index_adoption()?,
            Op::LightroomIdentityDelta { delta, reverse } => self.apply_lightroom_identity_delta(delta, reverse)?,
            Op::SetXmpIntent { id, expected, value } => {
                let actual = self.xmp_intents.get(&id).copied();
                if actual == expected {
                    match value {
                        Some(value) => Arc::make_mut(&mut self.xmp_intents).insert(id, value),
                        None => Arc::make_mut(&mut self.xmp_intents).remove(&id),
                    };
                    Op::SetXmpIntent { id, expected: value, value: actual }
                } else if matches!((expected, value),
                    (Some(from), Some(to)) if from.pending && !to.pending && from.version == to.version)
                {
                    // Retried/late acknowledgment: safe no-op. A stale *queue*
                    // must instead reject its whole enclosing metadata batch.
                    Op::Batch { ops: Vec::new() }
                } else {
                    return Err(CatalogError::Invalid("XMP intent preparation is stale".into()));
                }
            }
            Op::Batch { ops } => {
                let mut inverses = Vec::with_capacity(ops.len());
                for op in ops {
                    match self.apply_inner(op) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            // roll back what was applied: first what a batch inside this one could not take back
                            // (it was done last), then the inverses, newest first. A batch among them (the inverse
                            // of one that went through) goes op by op, in the order it lists them: as a whole it would
                            // stop at the first op that cannot go yet and be kept whole, to stop there again at the
                            // retry, while its later ops (the one that makes the first possible) never ran.
                            let mut todo = Vec::new();
                            let leftover = std::mem::take(&mut self.changes.leftover);
                            leftover.into_iter().chain(inverses.into_iter().rev()).for_each(|inv| unbatch(inv, &mut todo));
                            let mut left = Vec::new();
                            for inv in todo {
                                if self.apply_inner(inv.clone()).is_err() {
                                    left.push(inv);
                                }
                            }
                            self.changes.leftover = left;
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Op::Batch { ops: inverses }
            }
        })
    }

    fn apply_empty_lightroom_index_adoption(&mut self) -> Result<Op> {
        // A recovered owner is monotonic: replay must not revive it.
        if !matches!(self.lightroom_identity, lightroom_identity::LightroomIdentity::Unavailable) {
            self.initialize_empty_lightroom_identity()?;
        }
        Ok(Op::Batch { ops: Vec::new() })
    }

    fn apply_lightroom_identity_delta(&mut self, delta: Arc<lightroom_identity::LightroomDelta>, reverse: bool) -> Result<Op> {
        Ok(if self.lightroom_identity.apply_delta(&delta, reverse)? {
            Op::LightroomIdentityDelta { delta, reverse: !reverse }
        } else {
            Op::Batch { ops: Vec::new() }
        })
    }

    /// Ops that remove a photo permanently including album and stack memberships (one undoable
    /// batch).
    pub fn delete_permanently_ops(&self, id: PhotoId) -> Op {
        let mut ops: Vec<Op> = self
            .albums
            .values()
            .filter(|a| a.photos.contains(&id))
            .map(|a| Op::ChangeAlbumPhotos { id: a.id, out: vec![id], put: Vec::new() })
            .collect();
        ops.extend(self.remove_from_stacks_ops(&[id]));
        ops.push(Op::RemovePhoto { id });
        Op::Batch { ops }
    }

    /// Check memberships before an irreversible file operation. Any subset of the
    /// selection may leave, so validating only the batch where every file went
    /// would miss an invalid folder whose last member failed to move.
    pub fn check_removal_memberships(&self, selected: &std::collections::HashSet<PhotoId>) -> Result<()> {
        for album in self.albums.values() {
            if (album.folder || album.smart.is_some()) && album.photos.iter().any(|id| selected.contains(id)) {
                return Err(CatalogError::Invalid(format!("album {} cannot hold explicit photo membership", album.id.0)));
            }
        }
        for stack in self.stacks.values() {
            if stack.photos.iter().any(|id| selected.contains(id)) {
                self.validate_stack(stack.id, &stack.photos)?;
            }
        }
        Ok(())
    }

    /// [`Self::delete_permanently_ops`] for several photos at once. One op list built against the
    /// catalog as it is now: albums lose all of them in one write each, and stacks are shortened
    /// (or dissolved) once, however many of their photos go.
    pub fn delete_photos_permanently_ops(&self, ids: &[PhotoId]) -> Op {
        let gone: std::collections::HashSet<PhotoId> = ids.iter().copied().collect();
        let mut ops: Vec<Op> = self
            .albums
            .values()
            .filter(|a| a.photos.iter().any(|p| gone.contains(p)))
            .map(|a| Op::ChangeAlbumPhotos { id: a.id, out: a.photos.iter().copied().filter(|p| gone.contains(p)).collect(), put: Vec::new() })
            .collect();
        ops.extend(self.remove_from_stacks_ops(ids));
        ops.extend(gone.iter().map(|id| Op::RemovePhoto { id: *id }));
        Op::Batch { ops }
    }

    // ---- persistence

    /// Full snapshot as JSON.
    pub fn to_snapshot(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_snapshot(s: &str) -> Result<Catalog> {
        let mut c: Catalog = serde_json::from_str(s).map_err(|e| CatalogError::Corrupt(e.to_string()))?;
        c.lightroom_identity.validate().map_err(|e| CatalogError::Corrupt(e.to_string()))?;
        if !c.repair().is_empty() {
            c.retire_lightroom_identity();
        }
        Ok(c)
    }

    /// Make a catalog read from a snapshot hold together where a damaged or hand-edited file left
    /// it inconsistent, so nothing that relies on it can fail (code indexes stacks by the ids it
    /// finds in them, and walks folders up to the top): every photo, album and stack carries the
    /// id it is filed under; the id counters lie past every id in use; a stack keeps only photos
    /// in the catalog, once each, and goes when fewer than two are left; an album whose parent is
    /// missing, not a folder or inside itself moves to the top level; a photo keeps its newest
    /// [`HISTORY_LIMIT`] History steps. Returns what was changed (nothing, for a catalog this build
    /// wrote).
    pub fn repair(&mut self) -> Vec<String> {
        let mut changed = Vec::new();
        // Photos others hold are copied below (`Arc::make_mut`), which moves them in memory and strands the text kept
        // for their address ([`index::Indexes`]), and stacks and albums change outside `apply`: nothing derived is
        // kept across a repair, and the lookups are built again when asked.
        self.index = index::Indexes::default();
        self.stamps = segments::Stamps::default();
        self.kept = columns::Kept::default();
        // Segmentation grids shared by the snapshot this was read from (issue #2154): each
        // reference takes its grid's data, and the table is not kept — a live catalog always
        // stores the data inline, so masks render and serialize without the snapshot's table.
        // Resolving is the normal way a snapshot in this format reads (not reported); a
        // reference past the table is damage and is reported — that includes a reference into
        // an empty table, which is always dangling, so the table being empty does not skip it.
        let grids = std::mem::take(&mut self.grids);
        let mut dangling = 0usize;
        let mut done = ResolvedGrids::new();
        for p in self.photos.values_mut() {
            let photo = Arc::make_mut(p);
            for settings in photo.settings_holders_mut() {
                dangling = resolve_grids(settings, &grids, dangling, &mut done);
            }
        }
        if dangling > 0 {
            changed.push(format!("{dangling} segmentation grid reference(s) pointed past the shared table: cleared"));
        }
        for (id, p) in self.photos.iter_mut() {
            if p.id != *id {
                changed.push(format!("photo {} was filed as {}", p.id.0, id.0));
                Arc::make_mut(p).id = *id;
            }
            if p.captured.is_none() && !p.capture_provenance.is_unknown() {
                Arc::make_mut(p).capture_provenance = CaptureProvenance::Unknown;
                changed.push(format!("photo {}: capture evidence with no date was cleared", id.0));
            }
            if p.history.len() > HISTORY_LIMIT {
                let n = Arc::make_mut(p).trim_history();
                changed.push(format!("photo {}: {n} History step(s) beyond the newest {HISTORY_LIMIT} dropped", id.0));
            }
        }
        self.repair_tables(&mut changed);
        changed
    }

    /// Only a file-pointer/content operation can retire an existing positive
    /// proof. Include its exact reciprocal counterpart, never name neighbors.
    fn transfer_revocations(&self, op: &Op) -> Vec<PhotoId> {
        let mut ids = Vec::new();
        let mut pending = vec![op];
        while let Some(op) = pending.pop() {
            let id = match op {
                Op::SetFile { id, .. } | Op::Relink { id, .. } | Op::SetContent { id, .. } => *id,
                Op::Batch { ops } => {
                    pending.extend(ops);
                    continue;
                }
                _ => continue,
            };
            // Include the changed record itself even if it is added in the
            // same batch; the after-state is retired as well.
            ids.push(id);
        }
        self.expand_transfer_revocations(&mut ids);
        ids
    }

    fn expand_transfer_revocations(&self, ids: &mut Vec<PhotoId>) {
        let peers: Vec<_> = ids
            .iter()
            .filter_map(|id| {
                let peer = self.photos.get(id)?.transfer_exposure.as_ref()?.peer?;
                self.photos.get(&peer)?.transfer_exposure.as_ref().is_some_and(|proof| proof.peer == Some(*id)).then_some(peer)
            })
            .collect();
        ids.extend(peers);
        ids.sort_unstable();
        ids.dedup();
    }

    fn retire_transfer_ids(&mut self, ids: &[PhotoId]) {
        let mut retired = false;
        for id in ids {
            if self.photos.get(id).is_some_and(|p| p.transfer_exposure.as_ref().is_some_and(|proof| proof.peer.is_some())) {
                self.changes.now = Aspects::PRESENCE.with(Aspects::FILE);
                if let Ok(p) = self.photo_mut(*id) {
                    p.retire_transfer_peer();
                    retired = true;
                }
            }
        }
        if retired {
            match self.kept.settle(&self.photos) {
                Some(paired) => {
                    self.changes.now = Aspects::PRESENCE.with(Aspects::FILE);
                    paired.into_iter().for_each(|id| self.note_touched(id));
                }
                None => self.changes.forget(self.revision.saturating_add(1)),
            }
        }
    }

    /// Loading a damaged or selected backup must not carry dangling or one-sided
    /// transfer authority into a new library, where numeric PhotoIds can be reused.
    /// This deliberately does not derive a replacement from names or metadata.
    pub(crate) fn retire_invalid_transfer_pairs(&mut self, allow_positive: bool) -> usize {
        let path_matches = |p: &Photo, proof: &TransferExposure| matches!(&p.source, Source::File { path } if path == &proof.path);
        let invalid: Vec<PhotoId> = self
            .photos
            .values()
            .filter_map(|p| {
                let proof = p.transfer_exposure.as_ref()?;
                let peer = proof.peer?;
                let reciprocal = self.photos.get(&peer).is_some_and(|other| {
                    other.transfer_exposure.as_ref().is_some_and(|other_proof| other_proof.peer == Some(p.id) && path_matches(other, other_proof))
                });
                (!allow_positive || p.id.0 == 0 || peer.0 == 0 || peer == p.id || !path_matches(p, proof) || !reciprocal).then_some(p.id)
            })
            .collect();
        for id in &invalid {
            if let Ok(p) = self.photo_mut(*id) {
                p.retire_transfer_peer();
            }
        }
        if !invalid.is_empty() {
            self.kept = columns::Kept::default();
        }
        invalid.len()
    }

    /// [`Self::repair`] of everything but the photos themselves.
    fn repair_tables(&mut self, changed: &mut Vec<String>) {
        for (id, a) in self.albums.iter_mut() {
            if a.id != *id {
                changed.push(format!("album {} was filed as {}", a.id.0, id.0));
                a.id = *id;
            }
        }
        let photos = &self.photos;
        self.stacks.retain(|id, st| {
            if st.id != *id {
                changed.push(format!("stack {} was filed as {}", st.id.0, id.0));
                st.id = *id;
            }
            let mut seen = std::collections::HashSet::new();
            let before = st.photos.len();
            st.photos.retain(|p| photos.contains_key(p) && seen.insert(*p));
            if st.photos.len() != before {
                changed.push(format!("stack {}: {} missing or repeated photo(s) left out", id.0, before - st.photos.len()));
            }
            let keep = st.photos.len() >= 2;
            if !keep {
                changed.push(format!("stack {} had fewer than two photos: removed", id.0));
            }
            keep
        });
        // a photo in two stacks stays in the first
        let mut stacked = std::collections::HashSet::new();
        self.stacks.retain(|id, st| {
            let before = st.photos.len();
            st.photos.retain(|p| stacked.insert(*p));
            if st.photos.len() != before {
                changed.push(format!("stack {}: {} photo(s) already in another stack left out", id.0, before - st.photos.len()));
            }
            st.photos.len() >= 2
        });
        let albums: Vec<AlbumId> = self.albums.keys().copied().collect();
        // Validate each parent link once (CWE-407), caching only chains that now reach a root.
        // A cached bad verdict is not enough: skipping its ancestors would leave their broken
        // links/cycle intact when a lower-id child was the first to walk into that chain.
        let mut valid: std::collections::HashSet<AlbumId> = std::collections::HashSet::new();
        for id in albums {
            let mut walked: Vec<AlbumId> = Vec::new();
            let broken = {
                let mut cur = id;
                let mut on: std::collections::HashSet<AlbumId> = std::collections::HashSet::new();
                loop {
                    if valid.contains(&cur) {
                        break None;
                    }
                    if !on.insert(cur) {
                        // Detach one actual cycle node, not the child that first reached it.
                        break self.albums.get(&cur).and_then(|a| a.parent).map(|parent| (cur, parent));
                    }
                    walked.push(cur);
                    let Some(parent) = self.albums.get(&cur).and_then(|a| a.parent) else { break None };
                    if !self.albums.get(&parent).is_some_and(|a| a.folder) {
                        break Some((cur, parent));
                    }
                    cur = parent;
                }
            };
            if let Some((id, p)) = broken
                && let Some(a) = self.albums.get_mut(&id)
            {
                changed.push(format!("album {}: its folder {} is missing, not a folder or inside it: moved to the top level", id.0, p.0));
                a.parent = None;
            }
            // Only visited nodes are cached, after every one can reach the repaired root or a
            // previously validated chain. Unvisited ancestors never inherit a guessed verdict.
            valid.extend(walked);
        }
        let past = |last: Option<u64>| last.map_or(1, |v| v.saturating_add(1));
        let (photo, album, stack) = (
            past(self.photos.keys().last().map(|k| k.0)),
            past(self.albums.keys().last().map(|k| k.0)),
            past(self.stacks.keys().last().map(|k| k.0)),
        );
        if self.next_photo < photo || self.next_album < album || self.next_stack < stack {
            changed.push("id counters behind the ids in use: moved past them".into());
            self.next_photo = self.next_photo.max(photo);
            self.next_album = self.next_album.max(album);
            self.next_stack = self.next_stack.max(stack);
        }
        if !changed.is_empty() {
            // stacks and albums changed outside `apply`: what was worked out from the albums is made again (the guard of
            // [`Self::keeps_written_order`] too)
            self.plans = PlansMemo::default();
        }
    }

    /// Replay an op log (JSON lines) on top of `self`. A torn final line (crash mid-write) is ignored.
    pub fn replay(&mut self, log: &str) -> Result<usize> {
        let lines: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut n = 0;
        for (i, line) in lines.iter().enumerate() {
            match serde_json::from_str::<Op>(line) {
                Ok(op) => {
                    self.replay_op(op)?;
                    n += 1;
                }
                Err(e) if i + 1 == lines.len() => {
                    let _ = e;
                    break;
                }
                Err(e) => return Err(CatalogError::Corrupt(format!("log line {}: {e}", i + 1))),
            }
        }
        Ok(n)
    }

    /// Apply one op of a saved log: the one place that says which failures of a logged op are the log being replayed, not
    /// damage (`Journal::open` and [`Self::replay`] both go through it). A batch that was only partly taken back when it
    /// was applied is logged as it was ([`CatalogError::PartlyApplied`]) and fails the same way again, leaving the same
    /// changes, so replaying it counts as done; any other error is the caller's to handle.
    pub(crate) fn replay_op(&mut self, op: Op) -> Result<()> {
        if cull_receipt::contains(&op) {
            return Err(CatalogError::Invalid("Unnumbered log cannot install or clear Cull authority".into()));
        }
        if has_lightroom_identity_op(&op) {
            return Err(CatalogError::Invalid("Unnumbered log cannot install Lightroom migration identity".into()));
        }
        match self.apply(op) {
            Ok(_) | Err(CatalogError::PartlyApplied { .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Only the numbered journal may replay a receipt-bearing record.
    pub(crate) fn replay_numbered(&mut self, op: Op, seq: u64) -> Result<()> {
        if !cull_receipt::contains(&op) {
            return match self.apply_checked(op) {
                Ok(_) | Err(CatalogError::PartlyApplied { .. }) => Ok(()),
                Err(e) => Err(e),
            };
        }
        if matches!(op, Op::SetCullReceipt { receipt: None }) {
            self.apply(op).map(drop)
        } else {
            // Partial application is impossible for a successfully committed
            // receipt. Propagate any failure rather than counting it replayed.
            self.apply_cull_decision(op, seq).map(drop)
        }
    }

    /// [`Self::replay_op`] for a library that has lost photos ([`Journal::open_mended`]): a batch that names one of them
    /// is made as far as it can be. Every op is attempted; the first error is reported even if later ops succeeded.
    pub(crate) fn replay_what_is_left(&mut self, op: Op) -> Result<()> {
        self.retire_cull_receipt();
        self.retire_lightroom_identity();
        match op {
            Op::SetCullReceipt { .. } | Op::AdoptEmptyLightroomIndex | Op::LightroomIdentityDelta { .. } => Ok(()),
            Op::Batch { ops } => {
                let mut done = Ok(());
                for op in ops {
                    let one = self.replay_what_is_left(op);
                    if done.is_ok() {
                        done = one;
                    }
                }
                done
            }
            op => self.replay_op(op),
        }
    }

    pub fn op_to_log_line(op: &Op) -> String {
        let mut s = serde_json::to_string(op).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// A batch may have removed a record after replacing its file. Do not let the
/// returned AddPhoto inverse bring that retired publication back into authority.
fn strip_transfer_inverse(op: &mut Op, revoked: &[PhotoId]) {
    match op {
        Op::AddPhoto { photo } if revoked.binary_search(&photo.id).is_ok() => photo.retire_transfer_peer(),
        Op::Batch { ops } => ops.iter_mut().for_each(|op| strip_transfer_inverse(op, revoked)),
        _ => {}
    }
}

/// Whether `op` changes which albums a smart album tests: it adds or removes an album, or changes
/// rules (alone or in a batch).
fn changes_what_albums_test(op: &Op) -> bool {
    // listed kind by kind (as in `apply_inner`), so a new kind has to be put on one side
    match op {
        Op::AddAlbum { .. } | Op::RemoveAlbum { .. } | Op::SetAlbumRules { .. } => true,
        Op::Batch { ops } => ops.iter().any(changes_what_albums_test),
        Op::AddPhoto { .. }
        | Op::RemovePhoto { .. }
        | Op::SetDeleted { .. }
        | Op::SetLocal { .. }
        | Op::SetContent { .. }
        | Op::SetEmbeddedLens { .. }
        | Op::SetLensChecked { .. }
        | Op::SetDngOrigin { .. }
        | Op::SetSidecarReadProfile { .. }
        | Op::SetAsShotWb { .. }
        | Op::SetSourceWb { .. }
        | Op::SetRating { .. }
        | Op::SetFlag { .. }
        | Op::SetLabel { .. }
        | Op::SetMeta { .. }
        | Op::SetCaptured { .. }
        | Op::SetCaptureProvenance { .. }
        | Op::SetFile { .. }
        | Op::Relink { .. }
        | Op::SetAnalysis { .. }
        | Op::SetStopHint { .. }
        | Op::SetFileFacts { .. }
        | Op::SetDevelop { .. }
        | Op::SetVersions { .. }
        | Op::SetHistory { .. }
        | Op::PushHistory { .. }
        | Op::SetHistoryCursor { .. }
        | Op::RenameAlbum { .. }
        | Op::MoveAlbum { .. }
        | Op::SetAlbumOrder { .. }
        | Op::SetAlbumPhotos { .. }
        | Op::ChangeAlbumPhotos { .. }
        | Op::SetAlbumPhotoOrder { .. }
        | Op::SetAlbumCover { .. }
        | Op::AddStack { .. }
        | Op::RemoveStack { .. }
        | Op::SetStack { .. }
        | Op::SetLabelName { .. }
        | Op::SetBrowsed { .. }
        | Op::SetKeyword { .. }
        | Op::SetFolderRecord { .. }
        | Op::SetXmpIntent { .. }
        | Op::SetCullReceipt { .. }
        | Op::AdoptEmptyLightroomIndex
        | Op::LightroomIdentityDelta { .. }
        | Op::SetLibrarySettings { .. } => false,
    }
}

fn has_lightroom_identity_op(op: &Op) -> bool {
    match op {
        Op::AdoptEmptyLightroomIndex | Op::LightroomIdentityDelta { .. } => true,
        Op::Batch { ops } => ops.iter().any(has_lightroom_identity_op),
        _ => false,
    }
}

fn validate_lightroom_adoption(op: &Op) -> Result<()> {
    if !matches!(op, Op::AdoptEmptyLightroomIndex) && has_lightroom_adoption(op) {
        return Err(CatalogError::Invalid("Lightroom identity adoption must be a separate system operation".into()));
    }
    Ok(())
}

fn has_lightroom_adoption(op: &Op) -> bool {
    match op {
        Op::AdoptEmptyLightroomIndex => true,
        Op::Batch { ops } => ops.iter().any(has_lightroom_adoption),
        _ => false,
    }
}

/// A partial rollback retires authority permanently. Its remaining inverse may still
/// restore the ordinary photo/album records, but cannot restore historical bindings.
fn strip_lightroom_inverse(op: &mut Op) {
    match op {
        Op::AdoptEmptyLightroomIndex | Op::LightroomIdentityDelta { .. } => *op = Op::Batch { ops: Vec::new() },
        Op::Batch { ops } => ops.iter_mut().for_each(strip_lightroom_inverse),
        _ => {}
    }
}

/// What `op` would do to `graph`, as far as loops go (which album tests which), without the
/// checks `apply` makes: an op it would refuse is refused there. `edited` gets the albums the op
/// is about, with their name when the op brings it.
fn foresee<'a>(graph: &mut AlbumGraph, op: &'a Op, edited: &mut Vec<(AlbumId, Option<&'a str>)>) {
    match op {
        Op::AddAlbum { album } => {
            // an id that is taken stays as it is: `apply` refuses the add
            if let std::collections::hash_map::Entry::Vacant(slot) = graph.leads_to.entry(album.id) {
                slot.insert(album.smart.as_deref().map(Filter::albums_tested));
                edited.push((album.id, Some(album.name.as_str())));
            }
        }
        Op::RemoveAlbum { id } => {
            graph.leads_to.remove(id);
        }
        Op::SetAlbumRules { id, rules } => {
            // only a smart album has rules: `apply` refuses them for another
            if let Some(tested) = graph.leads_to.get_mut(id).filter(|t| t.is_some()) {
                *tested = Some(rules.albums_tested());
                edited.push((*id, None));
            }
        }
        Op::Batch { ops } => ops.iter().for_each(|op| foresee(graph, op, edited)),
        _ => {}
    }
}

/// Which album tests which: what a smart album's photos depend on beyond its own rules. Made in
/// one look at the albums, for questions about all of them.
struct AlbumGraph {
    /// Every album; `Some(albums its rules test)` for a smart album, `None` for any other.
    leads_to: std::collections::HashMap<AlbumId, Option<Vec<AlbumId>>>,
}

impl AlbumGraph {
    fn of<'a>(albums: impl Iterator<Item = &'a Album>) -> AlbumGraph {
        AlbumGraph { leads_to: albums.map(|a| (a.id, a.smart.as_deref().map(Filter::albums_tested))).collect() }
    }

    /// The smart albums that lead back to themselves: those in a ring of albums leading to one
    /// another (a strongly connected part of more than one album), or testing themselves. One
    /// walk over the albums (Tarjan's, with its own stack rather than recursion: a chain of
    /// thousands of albums must not overflow the call stack).
    fn on_a_loop(&self) -> std::collections::BTreeSet<AlbumId> {
        // only what tests an album can be on a ring: number those
        let testing: Vec<(AlbumId, &[AlbumId])> =
            self.leads_to.iter().filter_map(|(id, tested)| tested.as_deref().filter(|t| !t.is_empty()).map(|t| (*id, t))).collect();
        let number: std::collections::HashMap<AlbumId, usize> = testing.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        let leads: Vec<Vec<usize>> = testing.iter().map(|(_, t)| t.iter().filter_map(|to| number.get(to).copied()).collect()).collect();
        const UNSEEN: usize = usize::MAX;
        let n = testing.len();
        // when each was first reached, the earliest still-open album it leads back to, the open
        // ones in the order reached, and whether each ended up on a ring
        let (mut reached, mut back) = (vec![UNSEEN; n], vec![0usize; n]);
        let (mut open, mut is_open, mut ringed) = (Vec::new(), vec![false; n], vec![false; n]);
        let mut clock = 0usize;
        for root in 0..n {
            if reached[root] != UNSEEN {
                continue;
            }
            // (album, how many of its leads were followed)
            let mut walk: Vec<(usize, usize)> = vec![(root, 0)];
            while let Some(&(v, followed)) = walk.last() {
                if followed == 0 && reached[v] == UNSEEN {
                    reached[v] = clock;
                    back[v] = clock;
                    clock += 1;
                    open.push(v);
                    is_open[v] = true;
                }
                if let Some(&w) = leads[v].get(followed) {
                    if let Some(top) = walk.last_mut() {
                        top.1 += 1;
                    }
                    if reached[w] == UNSEEN {
                        walk.push((w, 0));
                    } else if is_open[w] {
                        back[v] = back[v].min(reached[w]);
                    }
                    continue;
                }
                // every lead of `v` followed: it closes, and with it the ring it is the first of
                walk.pop();
                if let Some(&(parent, _)) = walk.last() {
                    back[parent] = back[parent].min(back[v]);
                }
                if back[v] == reached[v] {
                    let mut ring = Vec::new();
                    while let Some(w) = open.pop() {
                        is_open[w] = false;
                        ring.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if ring.len() > 1 || leads[v].contains(&v) {
                        ring.into_iter().for_each(|w| ringed[w] = true);
                    }
                }
            }
        }
        testing.iter().zip(&ringed).filter(|(_, ringed)| **ringed).map(|((id, _), _)| *id).collect()
    }
}

/// How siblings are listed: the ones with a place of their own by it, whether folder or album (a
/// folder can be put after albums by hand); then the others, folders first, by name. The id
/// settles any tie.
fn album_order_key(a: &Album) -> (bool, u32, bool, String, AlbumId) {
    (a.order.is_none(), a.order.unwrap_or(0), !a.folder, a.name.to_lowercase(), a.id)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_album_loops;
#[cfg(test)]
mod tests_album_order;
#[cfg(test)]
mod tests_background;
#[cfg(test)]
mod tests_changes;
#[cfg(test)]
mod tests_crash;
#[cfg(test)]
mod tests_custom_order;
#[cfg(test)]
mod tests_drive;
#[cfg(test)]
mod tests_folder_index;
#[cfg(test)]
mod tests_folder_records;
#[cfg(test)]
mod tests_folders;
#[cfg(test)]
mod tests_format_version;
#[cfg(test)]
mod tests_grids;
#[cfg(test)]
mod tests_index;
#[cfg(test)]
mod tests_journal;
#[cfg(test)]
mod tests_listing;
#[cfg(test)]
mod tests_local;
#[cfg(test)]
mod tests_lock;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_log_thread;
#[cfg(test)]
mod tests_looping_albums;
#[cfg(test)]
mod tests_opened_folder;
#[cfg(test)]
mod tests_pairs;
#[cfg(test)]
mod tests_policy;
#[cfg(test)]
mod tests_repair;
#[cfg(test)]
mod tests_rule_order;
#[cfg(test)]
mod tests_scale;
#[cfg(test)]
mod tests_search_text;
#[cfg(test)]
mod tests_segments;
#[cfg(test)]
mod tests_shared;
#[cfg(test)]
mod tests_stops;
#[cfg(test)]
mod tests_tally;
#[cfg(test)]
mod tests_torn_append;
