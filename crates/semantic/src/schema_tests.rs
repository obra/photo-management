use super::{MAX_HEADER, Result, Tower, admit, expected_schema, resident_bytes, validate_header};
use std::collections::BTreeMap;
fn expected() -> BTreeMap<String, Vec<usize>> {
    BTreeMap::from([("a".into(), vec![2]), ("b".into(), vec![1])])
}
#[test]
fn strict_header_accepts_and_rejects() {
    let good=br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]},"b":{"dtype":"F32","shape":[1],"data_offsets":[8,12]},"__metadata__":{"format":"pt"}}"#;
    assert!(validate_header(good, 12, &expected()).is_ok());
    let duplicate=br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]},"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]},"b":{"dtype":"F32","shape":[1],"data_offsets":[8,12]}}"#;
    assert!(validate_header(duplicate, 12, &expected()).is_err());
    let overlap = br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]},"b":{"dtype":"F32","shape":[1],"data_offsets":[4,8]}}"#;
    assert!(validate_header(overlap, 12, &expected()).is_err());
    let gap = br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]},"b":{"dtype":"F32","shape":[1],"data_offsets":[12,16]}}"#;
    assert!(validate_header(gap, 16, &expected()).is_err());
    let dtype = br#"{"a":{"dtype":"F16","shape":[2],"data_offsets":[0,4]},"b":{"dtype":"F32","shape":[1],"data_offsets":[4,8]}}"#;
    assert!(validate_header(dtype, 8, &expected()).is_err());
    let shape =
        br#"{"a":{"dtype":"F32","shape":[18446744073709551615,2],"data_offsets":[0,8]},"b":{"dtype":"F32","shape":[1],"data_offsets":[8,12]}}"#;
    assert!(validate_header(shape, 12, &expected()).is_err());
    let unknown=br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8],"foreign_path":"/etc/passwd"},"b":{"dtype":"F32","shape":[1],"data_offsets":[8,12]}}"#;
    assert!(validate_header(unknown, 12, &expected()).is_err());
    assert!(validate_header(good, 16, &expected()).is_err());
    assert!(validate_header(good, 8, &expected()).is_err());
    assert!(validate_header(&vec![b' '; MAX_HEADER + 1], 12, &expected()).is_err());
}
#[test]
fn production_inventory_exact_dimensions_and_bounds() -> Result<()> {
    let e = expected_schema();
    assert_eq!(e.len(), 408);
    assert_eq!(e.get("text_model.embeddings.token_embedding.weight"), Some(&vec![256000, 768]));
    assert_eq!(e.get("vision_model.embeddings.patch_embedding.weight"), Some(&vec![768, 3, 16, 16]));
    assert_eq!(e.get("vision_model.head.attention.in_proj_weight"), Some(&vec![2304, 768]));
    assert_eq!(e.get("text_model.encoder.layers.11.mlp.fc1.weight"), Some(&vec![3072, 768]));
    assert!(!e.contains_key("text_model.encoder.layers.12.mlp.fc1.weight"));
    let text = resident_bytes(Tower::Text)?;
    let image = resident_bytes(Tower::Image)?;
    assert!(text > 1_000_000_000 && text < 1_250_000_000);
    assert!(image > 300_000_000 && image < 500_000_000);
    assert!(text + image < 1_600_000_000);
    assert!(admit(Tower::Text, 64 * 1024 * 1024).is_err());
    assert!(admit(Tower::Image, resident_bytes(Tower::Image)?).is_err());
    assert!(admit(Tower::Image, 800 * 1024 * 1024).is_ok());
    Ok(())
}
