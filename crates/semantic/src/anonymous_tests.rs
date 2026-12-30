use super::{AnonymousQualificationTokenizer, AnonymousQualificationWeights, DESCRIPTOR, Error, File, MAX_BYTES, OFlags, Result, TOKENIZER_CAP, fs};
use crate::{
    QualificationTokenizer, QualificationTower, Tower,
    schema::{Weights, expected_schema},
};
use rustix::fs::Mode;
use std::{
    fs::DirBuilder,
    io::{Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, FileExt, MetadataExt},
    },
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const BUDGET: u64 = 2 << 30;

struct Root {
    path: PathBuf,
    file: File,
}
impl Root {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!("teststrip-anonymous-math-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        DirBuilder::new().mode(0o700).create(&path)?;
        let opened = fs::open(&path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty());
        match opened {
            Ok(fd) => Ok(Self { path, file: File::from(fd) }),
            Err(err) => {
                let _ = std::fs::remove_dir(path);
                Err(std::io::Error::from(err).into())
            }
        }
    }

    fn writer(&self) -> Result<File> {
        Ok(File::from(
            fs::openat(&self.file, ".", OFlags::TMPFILE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
                .map_err(std::io::Error::from)?,
        ))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.path);
    }
}

fn own_reopen(writer: &File, access: OFlags) -> Result<File> {
    let dir = fs::open("/proc/self/fd", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(std::io::Error::from)?;
    if fs::fstatfs(&dir).map_err(std::io::Error::from)?.f_type != fs::PROC_SUPER_MAGIC {
        return Err(Error::Model("procfs capability unavailable"));
    }
    Ok(File::from(fs::openat(&dir, writer.as_raw_fd().to_string(), access | OFlags::CLOEXEC, Mode::empty()).map_err(std::io::Error::from)?))
}

fn finish(writer: File) -> Result<File> {
    fs::fchmod(&writer, Mode::RUSR).map_err(std::io::Error::from)?;
    let reader = own_reopen(&writer, OFlags::RDONLY)?;
    let w = writer.metadata()?;
    let r = reader.metadata()?;
    if w.dev() != r.dev() || w.ino() != r.ino() || w.nlink() != 0 || r.nlink() != 0 {
        return Err(Error::Model("fixture descriptor object mismatch"));
    }
    drop(writer);
    Ok(reader)
}

fn small(root: &Root, bytes: &[u8]) -> Result<File> {
    let mut writer = root.writer()?;
    writer.write_all(bytes)?;
    finish(writer)
}

#[test]
#[ignore = "explicit real O_TMPFILE and own procfs descriptor capability; authored fixtures only"]
fn anonymous_math_admission_refuses_linked_writer_path_flags_wrong_mode_revision_and_sizes() -> Result<()> {
    let root = Root::new()?;
    let mut writer = root.writer()?;
    writer.write_all(&[0; 10])?;
    let wrong_mode = own_reopen(&writer, OFlags::RDONLY)?;
    assert!(AnonymousQualificationWeights::from_opened_fixture(wrong_mode, DESCRIPTOR.revision).is_err());
    fs::fchmod(&writer, Mode::RUSR).map_err(std::io::Error::from)?;
    assert!(AnonymousQualificationWeights::from_opened_fixture(writer.try_clone()?, DESCRIPTOR.revision).is_err());
    let path_only = own_reopen(&writer, OFlags::PATH)?;
    assert!(AnonymousQualificationWeights::from_opened_fixture(path_only, DESCRIPTOR.revision).is_err());
    let reader = finish(writer)?;
    assert!(AnonymousQualificationWeights::from_opened_fixture(reader.try_clone()?, "not-approved").is_err());
    // Existing linked math route remains strict, even for a descriptor that
    // the new separate anonymous math route admits.
    assert!(matches!(Weights::open(reader.try_clone()?, Tower::Image, BUDGET), Err(Error::Model("bounded owned regular file required"))));
    assert!(AnonymousQualificationWeights::from_opened_fixture(reader, DESCRIPTOR.revision).is_ok());

    // Linked fixture is created beneath the private directory and cleaned up
    // even if its admission unexpectedly succeeds.
    let named = fs::openat(&root.file, "linked", OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR)
        .map_err(std::io::Error::from)?;
    let mut named = File::from(named);
    let named_result = (|| -> Result<bool> {
        named.write_all(&[0; 10])?;
        fs::fchmod(&named, Mode::RUSR).map_err(std::io::Error::from)?;
        let linked = own_reopen(&named, OFlags::RDONLY)?;
        Ok(AnonymousQualificationWeights::from_opened_fixture(linked, DESCRIPTOR.revision).is_err())
    })();
    drop(named);
    fs::unlinkat(&root.file, "linked", fs::AtFlags::empty()).map_err(std::io::Error::from)?;
    assert!(named_result?);
    assert!(AnonymousQualificationWeights::from_opened_fixture(small(&root, &[0; 8])?, DESCRIPTOR.revision).is_err());
    assert!(AnonymousQualificationTokenizer::from_opened_fixture(small(&root, &[])?, DESCRIPTOR.revision).is_err());
    // Only a sparse authored tokenizer fixture; no large allocation/write.
    let oversized = root.writer()?;
    oversized.set_len(TOKENIZER_CAP as u64 + 1)?;
    assert!(AnonymousQualificationTokenizer::from_opened_fixture(finish(oversized)?, DESCRIPTOR.revision).is_err());
    assert!(std::fs::read_dir(&root.path)?.next().is_none());
    Ok(())
}

#[test]
#[ignore = "explicit real anonymous descriptor parser/size and budget refusal; no weights or model inference"]
fn malformed_anonymous_math_refuses_and_tokenizer_does_not_bypass_parser() -> Result<()> {
    let root = Root::new()?;
    let f = small(&root, &[0; 9])?;
    let input = AnonymousQualificationWeights::from_opened_fixture(f.try_clone()?, DESCRIPTOR.revision)?;
    assert!(matches!(QualificationTower::load_from_anonymous_fixture(input, Tower::Image, 1), Err(Error::Memory)));
    let input = AnonymousQualificationWeights::from_opened_fixture(f, DESCRIPTOR.revision)?;
    assert!(matches!(QualificationTower::load_from_anonymous_fixture(input, Tower::Image, BUDGET), Err(Error::Model("header length"))));
    let input = AnonymousQualificationTokenizer::from_opened_fixture(small(&root, b"{}")?, DESCRIPTOR.revision)?;
    assert!(QualificationTokenizer::from_anonymous_fixture(input).is_err());
    Ok(())
}

// The same exact full production inventory but sparse authored payload, used
// only to prove the ordinary parser/offset/tower path and tiny finite tensor.
// No fake model constructed, no inference, no original or model files. The
// logical length is large but the writes are bounded by header + 2*4 bytes.
fn sparse_schema(root: &Root) -> Result<File> {
    let mut writer = root.writer()?;
    let mut header = serde_json::Map::new();
    let mut offset = 0u64;
    let mut authored_offsets = [None, None];
    for (name, shape) in expected_schema() {
        let len = shape.iter().try_fold(4u64, |n, &d| n.checked_mul(d as u64)).ok_or(Error::Memory)?;
        let end = offset.checked_add(len).ok_or(Error::Memory)?;
        for (index, wanted) in ["vision_model.embeddings.patch_embedding.bias", "text_model.head.bias"].iter().enumerate() {
            if name == *wanted {
                authored_offsets[index] = Some(offset);
            }
        }
        header.insert(name, serde_json::json!({"dtype":"F32", "shape":shape, "data_offsets":[offset,end]}));
        offset = end;
    }
    let header = serde_json::to_vec(&header)?;
    let data = 8 + header.len() as u64;
    let logical_len = data.checked_add(offset).ok_or(Error::Memory)?;
    if header.len() > 64 * 1024 || logical_len > MAX_BYTES {
        return Err(Error::Model("fixture bounds"));
    }
    writer.write_all(&(header.len() as u64).to_le_bytes())?;
    writer.write_all(&header)?;
    writer.set_len(logical_len)?;
    for (maybe_offset, value) in authored_offsets.into_iter().zip([0.25f32, -0.5f32]) {
        let offset = maybe_offset.ok_or(Error::Model("fixture tensor missing"))?;
        writer.write_all_at(&value.to_le_bytes(), data + offset)?;
    }
    finish(writer)
}

#[test]
#[ignore = "explicit sparse authored full-inventory descriptor; reads two 768-element tensors, not a full model"]
fn anonymous_math_shares_full_schema_and_sequential_tower_tensor_reader() -> Result<()> {
    let root = Root::new()?;
    let file = sparse_schema(&root)?;
    const IMAGE: &str = "vision_model.embeddings.patch_embedding.bias";
    const TEXT: &str = "text_model.head.bias";
    // Prove real seek-to-start and sequential tower use with cloned File
    // aliases, rather than relying on initial shared cursor state.
    let mut shared_cursor = &file;
    shared_cursor.seek(SeekFrom::End(0))?;
    let input = AnonymousQualificationWeights::from_opened_fixture(file.try_clone()?, DESCRIPTOR.revision)?;
    let mut image = Weights::open_anonymous(input, Tower::Image, BUDGET)?;
    assert!(matches!(image.tensor(TEXT), Err(Error::Model("cross-tower read refused"))));
    let values = image.tensor(IMAGE)?.to_vec1::<f32>()?;
    assert_eq!(values.len(), 768);
    assert_eq!(values[0], 0.25);
    assert!(values[1..].iter().all(|v| *v == 0.0));
    drop(image);

    let input = AnonymousQualificationWeights::from_opened_fixture(file, DESCRIPTOR.revision)?;
    let mut text = Weights::open_anonymous(input, Tower::Text, BUDGET)?;
    assert!(matches!(text.tensor(IMAGE), Err(Error::Model("cross-tower read refused"))));
    let values = text.tensor(TEXT)?.to_vec1::<f32>()?;
    assert_eq!(values.len(), 768);
    assert_eq!(values[0], -0.5);
    assert!(values[1..].iter().all(|v| *v == 0.0));
    assert!(!crate::production_available());
    Ok(())
}
