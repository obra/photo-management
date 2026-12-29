use super::{
    Attention, DESCRIPTOR, DType, Device, EPS, Error, Layer, LayerNorm, Linear, MapHead, Mask, Mlp, QualificationTokenizer, Result, Tensor,
    Tokenizer, attention_values, configure, last_position, packed_qkv,
};
use candle_core::Module;
fn tensor(data: &[f32], shape: (usize, usize, usize)) -> Result<Tensor> {
    Ok(Tensor::from_slice(data, shape, &Device::Cpu)?)
}
#[test]
fn bidirectional_attention_uses_future_token() -> Result<()> {
    let q = tensor(&[0.0, 0.0], (1, 2, 1))?;
    let k = q.clone();
    let v = tensor(&[2.0, 6.0], (1, 2, 1))?;
    let y = attention_values(&q, &k, &v, 1, Mask::None)?;
    assert_eq!(y.flatten_all()?.to_vec1::<f32>()?, vec![4.0, 4.0]);
    assert!(attention_values(&q, &k, &v, 2, Mask::None).is_err());
    let invalid = [false, false];
    assert!(attention_values(&q, &k, &v, 1, Mask::Keep(&invalid)).is_err());
    let mask = [true, false];
    let y = attention_values(&q, &k, &v, 1, Mask::Keep(&mask))?;
    assert_eq!(y.flatten_all()?.to_vec1::<f32>()?, vec![2.0, 2.0]);
    Ok(())
}
#[test]
fn learned_probe_selects_not_cls_or_mean() -> Result<()> {
    let q = tensor(&[3.0], (1, 1, 1))?;
    let k = tensor(&[0.0, 1.0], (1, 2, 1))?;
    let v = tensor(&[1.0, 9.0], (1, 2, 1))?;
    let y = attention_values(&q, &k, &v, 1, Mask::None)?.flatten_all()?.to_vec1::<f32>()?;
    let expected = (1.0 + 9.0 * 3.0f32.exp()) / (1.0 + 3.0f32.exp());
    assert!((y[0] - expected).abs() < 1e-5);
    Ok(())
}
#[test]
fn final_position_is_not_eos_lookup() -> Result<()> {
    let t = tensor(&[1., 2., 3., 4., 5., 6.], (1, 3, 2))?;
    assert_eq!(last_position(&t)?.flatten_all()?.to_vec1::<f32>()?, vec![5., 6.]);
    assert!(last_position(&tensor(&[1., 2.], (1, 1, 2))?).is_ok());
    Ok(())
}
#[test]
fn packed_qkv_slicing_selects_expected_projection() -> Result<()> {
    let w = Tensor::from_slice(&[1f32, 0., 0., 1., 2., 0., 0., 2., 3., 0., 0., 3.], (6, 2), &Device::Cpu)?;
    let b = Tensor::from_slice(&[0f32, 1., 2., 3., 4., 5.], 6, &Device::Cpu)?;
    let [q, k, v] = packed_qkv(&w, &b, 2)?;
    let x = Tensor::from_slice(&[1f32, 2.], (1, 2), &Device::Cpu)?;
    assert_eq!(q.forward(&x)?.flatten_all()?.to_vec1::<f32>()?, vec![1., 3.]);
    assert_eq!(k.forward(&x)?.flatten_all()?.to_vec1::<f32>()?, vec![4., 7.]);
    assert_eq!(v.forward(&x)?.flatten_all()?.to_vec1::<f32>()?, vec![7., 11.]);
    Ok(())
}

fn identity(width: usize) -> Result<Linear> {
    Ok(Linear::new(Tensor::eye(width, DType::F32, &Device::Cpu)?, Some(Tensor::zeros(width, DType::F32, &Device::Cpu)?)))
}
fn zeros(i: usize, o: usize) -> Result<Linear> {
    Ok(Linear::new(Tensor::zeros((o, i), DType::F32, &Device::Cpu)?, Some(Tensor::zeros(o, DType::F32, &Device::Cpu)?)))
}
fn test_norm(width: usize) -> Result<LayerNorm> {
    Ok(LayerNorm::new(Tensor::ones(width, DType::F32, &Device::Cpu)?, Tensor::zeros(width, DType::F32, &Device::Cpu)?, EPS))
}
#[test]
fn map_head_full_residual_and_token_shape() -> Result<()> {
    let width = 12;
    let a = Attention { q: zeros(width, width)?, k: zeros(width, width)?, v: identity(width)?, o: identity(width)? };
    let head = MapHead {
        probe: Tensor::zeros((1, 1, width), DType::F32, &Device::Cpu)?,
        attn: a,
        n: test_norm(width)?,
        mlp: Mlp { first: zeros(width, 24)?, second: zeros(24, width)? },
    };
    let mut data = vec![2.0f32; width];
    data.extend(vec![6.0f32; width]);
    let x = Tensor::from_vec(data, (1, 2, width), &Device::Cpu)?;
    let z = head.forward(&x)?;
    assert_eq!(z.dims(), [1, width]);
    assert_eq!(z.flatten_all()?.to_vec1::<f32>()?, vec![4.0; width]);
    Ok(())
}
#[test]
fn encoder_zero_residual_paths_preserve_all_tokens() -> Result<()> {
    let width = 12;
    let layer = Layer {
        n1: test_norm(width)?,
        n2: test_norm(width)?,
        attention: Attention { q: zeros(width, width)?, k: zeros(width, width)?, v: zeros(width, width)?, o: zeros(width, width)? },
        mlp: Mlp { first: zeros(width, 24)?, second: zeros(24, width)? },
    };
    let data = (0..2 * width).map(|i| i as f32).collect::<Vec<_>>();
    let x = Tensor::from_vec(data.clone(), (1, 2, width), &Device::Cpu)?;
    assert_eq!(layer.forward(&x)?.flatten_all()?.to_vec1::<f32>()?, data);
    Ok(())
}
#[test]
fn local_tokenizer_preserves_case_unicode_eos_padding_and_truncation() -> Result<()> {
    // Small authored WordLevel tokenizer, NOT the official vocabulary. Test
    // only control-flow contract; direct public loader must reject this fixture.
    let j = r#"{
      "version":"1.0","truncation":null,"padding":null,
      "added_tokens":[
       {"id":0,"content":"<pad>","single_word":false,"lstrip":false,"rstrip":false,"normalized":false,"special":true},
       {"id":1,"content":"<eos>","single_word":false,"lstrip":false,"rstrip":false,"normalized":false,"special":true},
       {"id":2,"content":"<unk>","single_word":false,"lstrip":false,"rstrip":false,"normalized":false,"special":true}
      ],
      "normalizer":null,"pre_tokenizer":{"type":"Whitespace"},
      "post_processor":{"type":"TemplateProcessing","single":[{"Sequence":{"id":"A","type_id":0}},{"SpecialToken":{"id":"<eos>","type_id":0}}],"pair":[{"Sequence":{"id":"A","type_id":0}},{"Sequence":{"id":"B","type_id":1}}],"special_tokens":{"<eos>":{"id":"<eos>","ids":[1],"tokens":["<eos>"]}}},
      "decoder":null,"model":{"type":"WordLevel","vocab":{"<pad>":0,"<eos>":1,"<unk>":2,"cat":3,"CAT":4,"é":5,"É":6,"猫":7},"unk_token":"<unk>"}
    }"#;
    assert!(QualificationTokenizer::from_approved_json(j.as_bytes(), DESCRIPTOR.revision).is_err());
    let raw = Tokenizer::from_bytes(j.as_bytes()).map_err(|_| Error::Model("test tokenizer"))?;
    let t = configure(raw, 8)?;
    let upper = t.prepare("CAT É 猫")?;
    let lower = t.prepare("cat é 猫")?;
    assert_eq!(&upper.as_ids()[..5], &[4, 6, 7, 1, 0]);
    assert_eq!(&lower.as_ids()[..5], &[3, 5, 7, 1, 0]);
    assert!(upper.as_ids()[4..].iter().all(|v| *v == 0));
    assert!(lower.as_ids()[4..].iter().all(|v| *v == 0));
    let long = t.prepare(&"cat ".repeat(100))?;
    assert_eq!(long.as_ids()[63], 1);
    assert!(t.prepare(&"cat ".repeat(1000)).is_err());
    Ok(())
}
