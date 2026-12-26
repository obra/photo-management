//! Opening a library while the window goes on: a large one is read on a thread of its own ([`Session::start_opening`]),
//! says how far it has come ([`LibraryOpening::progress`]), and takes the place of the open one once it is all there
//! ([`Session::finish_opening`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use lightcraft_catalog::{LibraryLock, OpenedFolder};
use lightcraft_catalog::{LoadProgress, LoadReport};

#[cfg(not(target_arch = "wasm32"))]
use crate::library::{LibraryPlace, ReadLibrary};
use crate::{Result, Session};

/// A library that is being read. Dropping it gives the library up (the reading ends in its own time, and lets go of the
/// library then).
pub struct LibraryOpening {
    progress: Arc<LoadProgress>,
    seed_demo: bool,
    generation: u64,
    reading: Reading,
}

enum Reading {
    /// Read when it is asked for: the library this session has open, whose files mustn't change while they are read
    /// (and any library where there are no threads).
    Later(PathBuf),
    #[cfg(not(target_arch = "wasm32"))]
    Worker(std::thread::JoinHandle<Result<Read>>),
}

/// The library with its folder and the lock that keeps others out, held from before the first byte is read.
#[cfg(not(target_arch = "wasm32"))]
type Read = (Result<ReadLibrary>, OpenedFolder, Option<Arc<LibraryLock>>);

impl LibraryOpening {
    /// How many photos have been read, of how many.
    pub fn progress(&self) -> &Arc<LoadProgress> {
        &self.progress
    }

    /// Whether [`Session::finish_opening`] has nothing left to wait for.
    pub fn is_ready(&self) -> bool {
        match &self.reading {
            Reading::Later(_) => true,
            #[cfg(not(target_arch = "wasm32"))]
            Reading::Worker(worker) => worker.is_finished(),
        }
    }
}

impl Session {
    /// Start opening the library at `dir` as [`Session::open_library`] does, without waiting for its catalog. The
    /// session keeps the library it has, and can be worked in, until [`Session::finish_opening`].
    pub fn start_opening(&mut self, dir: impl AsRef<Path>, seed_demo: bool) -> Result<LibraryOpening> {
        let progress = Arc::<LoadProgress>::default();
        let dir = dir.as_ref();
        #[cfg(not(target_arch = "wasm32"))]
        if !self.has_open(dir) {
            let LibraryPlace { stores, folder, lock, .. } = self.library_at(dir)?;
            let (models, progress) = (self.denoise.models_dir.clone(), progress.clone());
            let read = {
                let progress = progress.clone();
                move || Ok((stores.read(models.as_deref(), &progress), folder, lock))
            };
            let worker = std::thread::Builder::new().name("open-library".into()).spawn(read);
            let worker = worker.map_err(|e| crate::EngineError::Other(format!("can't start opening the library: {e}")))?;
            return Ok(LibraryOpening { progress, seed_demo, generation: self.library_generation(), reading: Reading::Worker(worker) });
        }
        Ok(LibraryOpening { progress, seed_demo, generation: self.library_generation(), reading: Reading::Later(dir.to_path_buf()) })
    }

    /// Native desktop launch: even resolving and locking the folder happens on the worker.
    /// Only an unopened session may use this entry point. A remembered path is never created.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_opening_at_launch(&self, dir: PathBuf, existing_only: bool, seed_demo: bool) -> Result<LibraryOpening> {
        if self.library.is_some() {
            return Err(crate::EngineError::Other("startup requires an unopened session".into()));
        }
        let progress = Arc::<LoadProgress>::default();
        let work_progress = progress.clone();
        let models = self.denoise.models_dir.clone();
        let worker = std::thread::Builder::new()
            .name("startup-library".into())
            .spawn(move || {
                let mut unopened = Session::new();
                let LibraryPlace { stores, folder, lock, .. } = unopened.library_at_policy(&dir, existing_only)?;
                Ok((stores.read_for_startup(models.as_deref(), &work_progress, existing_only), folder, lock))
            })
            .map_err(|e| crate::EngineError::Other(format!("can't start opening the library: {e}")))?;
        Ok(LibraryOpening {
            progress,
            seed_demo: seed_demo && !existing_only,
            generation: self.library_generation(),
            reading: Reading::Worker(worker),
        })
    }

    /// Make a library that was read this session's (waiting for it, unless [`LibraryOpening::is_ready`]). On an error
    /// the session keeps the library it has.
    pub fn finish_opening(&mut self, opening: LibraryOpening) -> Result<&LoadReport> {
        if opening.generation != self.library_generation() {
            return Err(crate::EngineError::Other("the library changed while this open was pending".into()));
        }
        match opening.reading {
            Reading::Later(dir) => self.open_library(dir, opening.seed_demo),
            #[cfg(not(target_arch = "wasm32"))]
            Reading::Worker(worker) => {
                let (read, folder, mut lock) = worker.join().map_err(|_| crate::EngineError::Other("reading the library failed".into()))??;
                let read = read?;
                folder.check().map_err(|e| crate::EngineError::Other(format!("library folder disappeared: {e}")))?;
                self.save_before_switch()?;
                self.adopt(read, opening.seed_demo, &mut lock, Some(folder))?;
                self.loaded_report()
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use lightcraft_catalog::{FsStore, Journal, Op, Photo, PhotoId, Source};
    use serde_json::json;

    use super::*;
    use crate::EngineError;

    /// A folder for one test, with a library of `photos` photos in `lib`.
    fn library(tag: &str, photos: u64) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lc-opening-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut j, _, _) = Journal::open(Box::new(FsStore::open(dir.join("lib")).unwrap())).unwrap();
        let add = |id| {
            let name = format!("{id}.jpg");
            Op::AddPhoto { photo: Box::new(Photo::new(PhotoId(id), Source::File { path: format!("/p/{name}") }, &name, "JPEG", 60, 40, "2026")) }
        };
        j.append(&(1..=photos).map(add).collect::<Vec<_>>()).unwrap();
        dir
    }

    #[test]
    fn startup_missing_path_is_not_created_and_stale_result_never_adopts() {
        let dir = library("startup-guards", 2);
        let mut s = Session::new();
        let missing = dir.join("missing");
        let opening = s.start_opening_at_launch(missing.clone(), true, true).unwrap();
        assert!(s.finish_opening(opening).is_err());
        assert!(!missing.exists());
        assert!(s.library.is_none());

        let opening = s.start_opening_at_launch(dir.join("lib"), true, true).unwrap();
        s.open_library(dir.join("other"), false).unwrap();
        assert!(s.finish_opening(opening).is_err());
        assert!(s.library.as_ref().is_some_and(|l| l.dir.ends_with("other")));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn abandoned_ready_startup_does_not_adopt_and_releases_lock() {
        let dir = library("startup-abandoned", 2);
        let mut s = Session::new();
        let opening = s.start_opening_at_launch(dir.join("lib"), true, false).unwrap();
        while !opening.is_ready() {
            std::thread::yield_now();
        }
        assert!(s.library.is_none());
        drop(opening);
        let opening = s.start_opening_at_launch(dir.join("lib"), true, false).unwrap();
        s.finish_opening(opening).unwrap();
        assert_eq!(s.catalog.len(), 2);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Work goes on in the open library while the next one is read; what was done there is saved, and the new one takes
    /// its place when it is asked for.
    #[test]
    fn a_library_is_read_while_the_open_one_is_worked_in() {
        let dir = library("worked-in", 3);
        let mut s = Session::new();
        s.open_library(dir.join("first"), true).unwrap();
        let first = s.catalog.photos().next().unwrap().id;
        let opening = s.start_opening(dir.join("lib"), false).unwrap();
        s.execute("photo.rate", &json!({"ids": [first.0], "rating": 4})).unwrap();
        assert!(matches!(s.start_opening(dir.join("lib"), false), Err(EngineError::LibraryInUse(_))), "it is taken already");
        let progress = opening.progress().clone();
        let report = s.finish_opening(opening).unwrap();
        assert_eq!((report.replayed, report.created), (3, false));
        assert_eq!((s.catalog.len(), progress.upgrading()), (3, false));

        // back again: what was done in the first library is there. The one that is open can be opened, too
        for lib in ["first", "first", "lib"] {
            let opening = s.start_opening(dir.join(lib), false).unwrap();
            s.finish_opening(opening).unwrap();
            if lib == "first" {
                assert_eq!(s.catalog.photo(first).unwrap().rating, 4);
            }
        }
        assert_eq!(s.catalog.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A library that can't be read, or that is given up, leaves the open one as it is and isn't kept from anyone.
    #[test]
    fn a_library_that_is_not_taken_leaves_the_open_one_alone() {
        let dir = library("given-up", 2);
        let mut s = Session::new();
        s.open_library(dir.join("first"), true).unwrap();
        let photos = s.catalog.len();
        let given_up = s.start_opening(dir.join("lib"), false).unwrap();
        while !given_up.is_ready() {
            std::thread::yield_now();
        }
        drop(given_up);
        std::fs::write(dir.join("lib").join("catalog.snap"), b"{\"format\":\"lightcraft-catalog\"").unwrap();
        // (its thread lets go of it just after it is done)
        let opening = loop {
            match s.start_opening(dir.join("lib"), false) {
                Err(EngineError::LibraryInUse(_)) => std::thread::yield_now(),
                opening => break opening.unwrap(),
            }
        };
        assert!(matches!(s.finish_opening(opening), Err(EngineError::Catalog(_))));
        assert_eq!(s.catalog.len(), photos);
        assert!(s.library.as_ref().is_some_and(|l| l.dir.ends_with("first")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
