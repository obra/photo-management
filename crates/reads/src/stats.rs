/// The middle value; 0 for none. Reorders `v`.
pub(crate) fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let at = v.len() / 2;
    *v.select_nth_unstable_by(at, f32::total_cmp).1
}

/// The value a share `p` of the others lie under; 0 for none. Reorders `v`.
pub(crate) fn rank(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let at = ((v.len() - 1) as f32 * p) as usize;
    *v.select_nth_unstable_by(at, f32::total_cmp).1
}

/// The middle of some differences and how far it can be off by chance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Middle {
    pub value: f32,
    pub error: f32,
    pub count: usize,
}

pub(crate) fn middle(v: &mut [f32]) -> Middle {
    let value = median(v);
    let mut off: Vec<f32> = v.iter().map(|x| (x - value).abs()).collect();
    // 1.4826 turns the middle deviation into a standard one; 1.2533 is how much worse a median is than a mean.
    let error = 1.2533 * 1.4826 * median(&mut off) / (v.len().max(1) as f32).sqrt();
    Middle { value, error, count: v.len() }
}
