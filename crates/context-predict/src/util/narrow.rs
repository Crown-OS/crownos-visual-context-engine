/// Rounds an `f64` to the nearest `f32`. Model masses and probabilities are `f32` to keep the
/// tables small, but some sums and exponents are done in `f64` for range and precision.
#[expect(
    clippy::cast_possible_truncation,
    reason = "rounding to f32 is the purpose of this function"
)]
pub(crate) const fn to_f32(value: f64) -> f32 {
    value as f32
}
