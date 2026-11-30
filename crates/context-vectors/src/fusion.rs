use std::collections::HashMap;
use std::hash::Hash;

/// Reciprocal rank fusion of ranked lists, best first: each item scores Σ 1 / (k + rank). It
/// needs no calibration between the lists (docs/09 §25.2), and k = 60 is the usual start.
pub fn reciprocal_rank_fusion<T: Clone + Eq + Hash>(lists: &[Vec<T>], k: f32) -> Vec<(T, f32)> {
    let mut scores: HashMap<T, f32> = HashMap::new();
    let mut order: Vec<T> = Vec::new();
    for list in lists {
        for (rank, item) in list.iter().enumerate() {
            let score = scores.entry(item.clone()).or_insert_with(|| {
                order.push(item.clone());
                0.0
            });
            *score += 1.0 / (k + rank as f32 + 1.0);
        }
    }
    let mut fused: Vec<(T, f32)> = order
        .into_iter()
        .filter_map(|item| scores.get(&item).map(|score| (item.clone(), *score)))
        .collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1));
    fused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_in_both_lists_wins() {
        let fused = reciprocal_rank_fusion(&[vec!["a", "b", "c"], vec!["c", "d"]], 60.0);
        assert_eq!(fused.first().map(|(item, _)| *item), Some("c"));
        assert_eq!(fused.len(), 4);
    }
}
