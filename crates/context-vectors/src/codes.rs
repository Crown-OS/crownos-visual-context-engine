/// The sign of each dimension, 64 dimensions to a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitCode(pub Vec<u64>);

/// Each dimension as an i8, and the scale that gives the value back: `value ≈ code × scale`.
#[derive(Debug, Clone, PartialEq)]
pub struct Int8Code {
    pub values: Vec<i8>,
    pub scale: f32,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QuantizeError {
    #[error("a vector with no dimensions")]
    Empty,
    #[error("a vector holds a value that is not a finite number")]
    NotFinite,
}

/// Both codes of `vector`.
///
/// # Errors
///
/// Fails on an empty vector or one with NaN or infinity in it.
pub fn quantize(vector: &[f32]) -> Result<(BitCode, Int8Code), QuantizeError> {
    if vector.is_empty() {
        return Err(QuantizeError::Empty);
    }
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(QuantizeError::NotFinite);
    }
    let mut bits = vec![0_u64; vector.len().div_ceil(64)];
    for (index, value) in vector.iter().enumerate() {
        if *value > 0.0
            && let Some(word) = bits.get_mut(index / 64)
        {
            *word |= 1 << (index % 64);
        }
    }
    let largest = vector
        .iter()
        .fold(0.0_f32, |largest, value| largest.max(value.abs()));
    let scale = if largest == 0.0 { 1.0 } else { largest / 127.0 };
    let values = vector.iter().map(|value| to_code(value / scale)).collect();
    Ok((BitCode(bits), Int8Code { values, scale }))
}

/// The value rounded and clamped to ±127, so the cast keeps it whole.
#[allow(clippy::cast_possible_truncation)]
const fn to_code(value: f32) -> i8 {
    value.round().clamp(-127.0, 127.0) as i8
}

impl Int8Code {
    /// The cosine similarity of the two vectors that the codes stand for.
    pub fn cosine(&self, other: &Self) -> f64 {
        let (mut dot, mut left, mut right) = (0_i64, 0_i64, 0_i64);
        for (a, b) in self.values.iter().zip(&other.values) {
            let (a, b) = (i64::from(*a), i64::from(*b));
            dot += a * b;
            left += a * a;
            right += b * b;
        }
        if left == 0 || right == 0 {
            return 0.0;
        }
        dot as f64 / ((left as f64).sqrt() * (right as f64).sqrt())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.scale.to_le_bytes().to_vec();
        bytes.extend(self.values.iter().map(|value| value.to_le_bytes()[0]));
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (scale, values) = bytes.split_first_chunk::<4>()?;
        Some(Self {
            scale: f32::from_le_bytes(*scale),
            values: values
                .iter()
                .map(|byte| i8::from_le_bytes([*byte]))
                .collect(),
        })
    }
}

impl BitCode {
    pub fn hamming(&self, other: &Self) -> u32 {
        self.0
            .iter()
            .zip(&other.0)
            .map(|(a, b)| (a ^ b).count_ones())
            .sum()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(
            bytes
                .chunks(8)
                .map(|chunk| {
                    let mut word = [0_u8; 8];
                    word.iter_mut()
                        .zip(chunk)
                        .for_each(|(slot, byte)| *slot = *byte);
                    u64::from_le_bytes(word)
                })
                .collect(),
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn codes_keep_the_direction_of_a_vector() {
        let vector: Vec<f32> = (0..256)
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0)
            .collect();
        let (bits, int8) = quantize(&vector).unwrap();
        assert_eq!(bits.0.len(), 4);
        assert!((int8.cosine(&int8) - 1.0).abs() < 1e-4);
        let opposite: Vec<f32> = vector.iter().map(|value| -value).collect();
        let (opposite_bits, opposite_int8) = quantize(&opposite).unwrap();
        assert!(int8.cosine(&opposite_int8) < -0.99);
        assert!(bits.hamming(&opposite_bits) > 240);
    }

    #[test]
    fn codes_go_through_bytes_and_back() {
        let (bits, int8) = quantize(&[0.5, -0.25, 1.0, 0.0]).unwrap();
        assert_eq!(BitCode::from_bytes(&bits.to_bytes()), bits);
        assert_eq!(Int8Code::from_bytes(&int8.to_bytes()), Some(int8));
    }

    #[test]
    fn bad_vectors_are_refused() {
        assert_eq!(quantize(&[]), Err(QuantizeError::Empty));
        assert_eq!(quantize(&[f32::NAN]), Err(QuantizeError::NotFinite));
    }
}
