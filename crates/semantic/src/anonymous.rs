//! Explicit Linux research descriptor intake. This is admission to mathematical
//! qualification, not model installation approval. There is no path, transport,
//! source registry, persisted receipt or production activation here.
use super::{DESCRIPTOR, Error, Result, native::TOKENIZER_CAP, schema::MAX_BYTES};
use rustix::fs::{self, OFlags};
use std::{fs::File, os::unix::fs::MetadataExt};

struct AnonymousRegular {
    file: File,
    len: u64,
}

fn admit(file: File, revision: &str, min: u64, max: u64) -> Result<AnonymousRegular> {
    if revision != DESCRIPTOR.revision {
        return Err(Error::Model("unapproved source revision"));
    }
    let m = file.metadata()?;
    let flags = fs::fcntl_getfl(&file).map_err(std::io::Error::from)?;
    if !m.is_file()
        || m.nlink() != 0
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o7777 != 0o400
        || flags.contains(OFlags::PATH)
        || flags & OFlags::ACCMODE != OFlags::RDONLY
        || !(min..=max).contains(&m.len())
    {
        return Err(Error::Model("bounded anonymous read-only descriptor required"));
    }
    Ok(AnonymousRegular { file, len: m.len() })
}

/// Typed math input. A caller cannot infer publisher provenance from this type.
/// The caller must own a live approved acquisition and serialize both tower
/// constructions, because cloned File handles can share seek position.
pub struct AnonymousQualificationWeights(AnonymousRegular);
impl AnonymousQualificationWeights {
    pub fn from_opened_fixture(file: File, revision: &str) -> Result<Self> {
        Ok(Self(admit(file, revision, 9, MAX_BYTES)?))
    }

    pub(super) fn into_parts(self) -> (File, u64) {
        (self.0.file, self.0.len)
    }
}

/// Separate tokenizer math input. Never substitutes for an installed-source
/// capability or bypasses the fixed tokenizer schema.
pub struct AnonymousQualificationTokenizer(AnonymousRegular);
impl AnonymousQualificationTokenizer {
    pub fn from_opened_fixture(file: File, revision: &str) -> Result<Self> {
        Ok(Self(admit(file, revision, 1, TOKENIZER_CAP as u64)?))
    }

    pub(super) fn into_parts(self) -> (File, u64) {
        (self.0.file, self.0.len)
    }
}

#[cfg(test)]
#[path = "anonymous_tests.rs"]
mod tests;
