//! Explicit isolated qualification example, not built by ordinary app build.
//! Requires approved fixture and data directories, never downloads.
#[cfg(not(any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
fn main() {
    eprintln!("semantic CPU qualification unsupported");
    std::process::exit(2);
}
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64")))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    supported::run()
}
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64")))]
mod supported {
    use lightcraft_semantic::{DESCRIPTOR, PreparedImage, PreparedTokens, QualificationTokenizer, QualificationTower, Tower};
    use serde::Deserialize;
    use std::{
        fs::{self, File},
        io::{Read, Write},
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
        time::Instant,
    };
    type AnyResult<T> = Result<T, Box<dyn std::error::Error>>;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fixture {
        sizes: Vec<[usize; 2]>,
        texts: Vec<String>,
    }
    fn file(path: &Path, cap: u64) -> AnyResult<File> {
        let a = fs::symlink_metadata(path)?;
        if !a.is_file() || a.file_type().is_symlink() || a.nlink() != 1 || a.len() > cap {
            return Err("nonregular or oversized fixture/source".into());
        }
        let f = File::open(path)?;
        let m = f.metadata()?;
        if !m.is_file() || m.nlink() != 1 || m.len() > cap {
            return Err("opened source invalid".into());
        }
        Ok(f)
    }
    fn read(path: &Path, cap: u64) -> AnyResult<Vec<u8>> {
        let mut bytes = Vec::new();
        file(path, cap)?.take(cap + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > cap {
            return Err("bounded fixture read".into());
        }
        Ok(bytes)
    }
    fn floats(b: &[u8]) -> AnyResult<Vec<f32>> {
        if b.len() % 4 != 0 {
            return Err("float length".into());
        }
        Ok(b.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect())
    }
    fn ids(b: &[u8]) -> AnyResult<Vec<u32>> {
        if b.len() != 256 {
            return Err("token length".into());
        }
        Ok(b.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect())
    }
    fn write_floats(p: &Path, v: &[f32]) -> AnyResult<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(p)?;
        for x in v {
            f.write_all(&x.to_le_bytes())?
        }
        Ok(())
    }
    fn write_ids(p: &Path, v: &[u32]) -> AnyResult<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(p)?;
        for x in v {
            f.write_all(&x.to_le_bytes())?
        }
        Ok(())
    }
    pub(super) fn run() -> AnyResult<()> {
        if std::env::var("TESTSTRIP_SEMANTIC_QUALIFICATION_ONLY").ok().as_deref() != Some(DESCRIPTOR.revision) {
            return Err("explicit pinned qualification scope required".into());
        }
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        let [tower, mode, source, fixture, out, budget] = args.as_slice() else {
            return Err("usage: qualification image|text prepared|native SOURCE FIXTURES OUT BUDGET_BYTES".into());
        };
        let t = match tower.as_str() {
            "image" => Tower::Image,
            "text" => Tower::Text,
            _ => return Err("invalid tower".into()),
        };
        let native = match mode.as_str() {
            "native" => true,
            "prepared" => false,
            _ => return Err("invalid prep route".into()),
        };
        let source = PathBuf::from(source.as_str());
        let fixture = PathBuf::from(fixture.as_str());
        let out = PathBuf::from(out.as_str());
        if !fs::symlink_metadata(&source)?.is_dir() || !fs::symlink_metadata(&fixture)?.is_dir() {
            return Err("explicit owned directories required".into());
        }
        fs::create_dir(&out)?; // never overwrite existing output
        let meta: Fixture = serde_json::from_slice(&read(&fixture.join("fixture.json"), 32 * 1024)?)?;
        if meta.sizes.len() != 8 || meta.texts.len() != 13 {
            return Err("expected all 8 image and 13 text qualification fixtures".into());
        }
        let start = Instant::now();
        let model = QualificationTower::load_from_opened_file(
            file(&source.join("model.safetensors"), 1_600_000_000)?,
            DESCRIPTOR.revision,
            t,
            budget.parse()?,
        )?;
        eprintln!("load_ms {:.3}", start.elapsed().as_secs_f64() * 1000.0);
        match t {
            Tower::Image => {
                for (i, size) in meta.sizes.iter().enumerate() {
                    let tag = format!("{i:02}");
                    let p = if native {
                        let n = size[0].checked_mul(size[1]).and_then(|n| n.checked_mul(3)).ok_or("RGB size overflow")?;
                        if n > 48 * 1024 * 1024 {
                            return Err("RGB fixture size bound".into());
                        }
                        PreparedImage::from_rgb(size[0], size[1], &read(&fixture.join(format!("raw-{tag}.rgb")), n as u64)?)?
                    } else {
                        PreparedImage::from_chw(floats(&read(&fixture.join(format!("image-{tag}.f32le")), 3 * 224 * 224 * 4)?)?)?
                    };
                    let connected = Instant::now();
                    let feat = model.raw_image_features(&p)?;
                    eprintln!("image {i} infer_ms {:.3}", connected.elapsed().as_secs_f64() * 1000.0);
                    write_floats(&out.join(format!("image-{tag}.f32le")), p.as_chw())?;
                    write_floats(&out.join(format!("feature-{tag}.f32le")), &feat)?;
                }
            }
            Tower::Text => {
                let tokenizer = if native {
                    Some(QualificationTokenizer::from_approved_json(&read(&source.join("tokenizer.json"), 36_000_000)?, DESCRIPTOR.revision)?)
                } else {
                    None
                };
                for (i, prompt) in meta.texts.iter().enumerate() {
                    let tag = format!("{i:02}");
                    let p = match &tokenizer {
                        Some(t) => t.prepare(prompt)?,
                        None => PreparedTokens::from_ids(&ids(&read(&fixture.join(format!("text-{tag}.u32le")), 256)?)?)?,
                    };
                    let start = Instant::now();
                    let v = model.raw_text_features(&p)?;
                    eprintln!("text {i} infer_ms {:.3}", start.elapsed().as_secs_f64() * 1000.0);
                    write_ids(&out.join(format!("text-{tag}.u32le")), p.as_ids())?;
                    write_floats(&out.join(format!("feature-{tag}.f32le")), &v)?;
                }
            }
        }
        Ok(())
    }
}
