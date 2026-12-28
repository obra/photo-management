use super::{DESCRIPTOR, Embedding, PreparedImage, PreparedTokens, Result, production_available};
#[test]
fn descriptor_is_fixed_and_dormant() {
    let d = DESCRIPTOR;
    assert_eq!((d.width, d.layers, d.heads, d.intermediate), (768, 12, 12, 3072));
    assert_eq!((d.vocab, d.context, d.side, d.patch, d.patches), (256000, 64, 224, 16, 196));
    assert_eq!(d.revision, "75de2d55ec2d0b4efc50b3e9ad70dba96a7b2fa2");
    assert!(!production_available());
}
#[test]
fn prepared_input_validates_and_normalizes() -> Result<()> {
    let mut rgb = vec![0u8; 224 * 224 * 3];
    rgb[0] = 255;
    rgb[1] = 127;
    rgb[2] = 64;
    let x = PreparedImage::from_rgb(224, 224, &rgb)?;
    assert_eq!(x.as_chw().len(), 3 * 224 * 224);
    assert_eq!(x.as_chw()[0], 1.0);
    assert!((x.as_chw()[224 * 224] - (127.0f32 / 255.0 * 2.0 - 1.0)).abs() < 1e-6);
    assert!((x.as_chw()[2 * 224 * 224] - (64.0f32 / 255.0 * 2.0 - 1.0)).abs() < 1e-6);
    assert!(PreparedImage::from_rgb(usize::MAX, 224, &[]).is_err());
    assert!(PreparedImage::from_rgb(0, 224, &[]).is_err());
    assert!(PreparedImage::from_rgb(224, 224, &[]).is_err());
    let y = PreparedImage::from_rgb(5, 3, &[127u8; 45])?;
    assert!(y.as_chw().iter().all(|v| (*v - (127.0f32 / 255.0 * 2.0 - 1.0)).abs() < 1e-6));
    let mut bad = vec![0.0; 3 * 224 * 224];
    bad[1] = f32::NAN;
    assert!(PreparedImage::from_chw(bad).is_err());
    assert!(PreparedImage::from_chw(vec![0.0; 4]).is_err());
    Ok(())
}
#[test]
fn token_shape_and_vector_bounds() -> Result<()> {
    let mut ids = [0u32; 64];
    ids[0] = 16;
    ids[1] = 1;
    assert_eq!(PreparedTokens::from_ids(&ids)?.as_ids(), &ids);
    assert!(PreparedTokens::from_ids(&[1, 0]).is_err());
    ids[2] = 256000;
    assert!(PreparedTokens::from_ids(&ids).is_err());
    ids[2] = 0;
    ids[1] = 0;
    assert!(PreparedTokens::from_ids(&ids).is_err());
    let mut v = [0.0; 768];
    v[0] = 3.0;
    v[1] = 4.0;
    let unit = Embedding::from_raw(&v)?;
    assert!((unit.values()[0] - 0.6).abs() < 1e-6);
    assert!((unit.values()[1] - 0.8).abs() < 1e-6);
    v[0] = f32::INFINITY;
    assert!(Embedding::from_raw(&v).is_err());
    assert!(Embedding::from_raw(&[0.0; 768]).is_err());
    assert!(Embedding::from_raw(&[1.0; 767]).is_err());
    Ok(())
}
