use crate::codes::{BitCode, Int8Code};

/// The bit codes of every stored vector, in memory. The int8 codes stay in the store and are
/// read only for the candidates of a query.
#[derive(Debug, Default)]
pub struct BitIndex {
    ids: Vec<i64>,
    codes: Vec<BitCode>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Neighbour {
    pub id: i64,
    pub similarity: f64,
}

impl BitIndex {
    pub fn insert(&mut self, id: i64, code: BitCode) {
        if let Some(index) = self.ids.iter().position(|known| *known == id) {
            if let Some(slot) = self.codes.get_mut(index) {
                *slot = code;
            }
            return;
        }
        self.ids.push(id);
        self.codes.push(code);
    }

    pub fn remove(&mut self, id: i64) {
        if let Some(index) = self.ids.iter().position(|known| *known == id) {
            self.ids.swap_remove(index);
            self.codes.swap_remove(index);
        }
    }

    pub const fn len(&self) -> usize {
        self.ids.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The `count` ids nearest to `query` by Hamming distance, nearest first.
    pub fn candidates(&self, query: &BitCode, count: usize, excluded: Option<i64>) -> Vec<i64> {
        let mut scored: Vec<(u32, i64)> = self
            .ids
            .iter()
            .zip(&self.codes)
            .filter(|(id, _)| Some(**id) != excluded)
            .map(|(id, code)| (query.hamming(code), *id))
            .collect();
        let count = count.min(scored.len());
        if count == 0 {
            return Vec::new();
        }
        scored.select_nth_unstable_by_key(count - 1, |(distance, _)| *distance);
        scored.truncate(count);
        scored.sort_unstable_by_key(|(distance, _)| *distance);
        scored.into_iter().map(|(_, id)| id).collect()
    }
}

/// The candidates ordered again by int8 cosine similarity, best first.
pub fn rescore(query: &Int8Code, candidates: Vec<(i64, Int8Code)>) -> Vec<Neighbour> {
    let mut neighbours: Vec<Neighbour> = candidates
        .into_iter()
        .map(|(id, code)| Neighbour {
            id,
            similarity: query.cosine(&code),
        })
        .collect();
    neighbours.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
    neighbours
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::codes::quantize;

    /// A different pseudo-random vector for each seed (splitmix64).
    fn vector(seed: u32) -> Vec<f32> {
        (0..256_u64)
            .map(|dimension| {
                let mut z = (u64::from(seed) << 8 | dimension).wrapping_add(0x9e37_79b9_7f4a_7c15);
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                (z % 2_000) as f32 / 1_000.0 - 1.0
            })
            .collect()
    }

    #[test]
    fn the_nearest_vector_comes_first_and_a_scan_of_a_hundred_thousand_is_fast() {
        let mut index = BitIndex::default();
        for seed in 0..100_000 {
            let (bits, _) = quantize(&vector(seed)).unwrap();
            index.insert(i64::from(seed), bits);
        }
        let mut query = vector(4_242);
        query.iter_mut().take(10).for_each(|value| *value *= 0.5);
        let (bits, _) = quantize(&query).unwrap();
        let started = std::time::Instant::now();
        let candidates = index.candidates(&bits, 200, None);
        let took = started.elapsed();
        assert_eq!(candidates.first(), Some(&4_242));
        assert!(took.as_millis() < 50, "the scan took {took:?}");
    }

    #[test]
    fn rescoring_orders_by_cosine() {
        let (_, query) = quantize(&[1.0, 0.0, 0.0]).unwrap();
        let (_, near) = quantize(&[0.9, 0.1, 0.0]).unwrap();
        let (_, far) = quantize(&[0.0, 1.0, 0.0]).unwrap();
        let ordered = rescore(&query, vec![(2, far), (1, near)]);
        assert_eq!(ordered.first().map(|neighbour| neighbour.id), Some(1));
    }
}
