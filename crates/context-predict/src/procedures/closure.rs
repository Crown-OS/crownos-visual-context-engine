//! Closure checks in the style of BIDE+ (Wang and Han, ICDE 2004). A pattern is not closed
//! when a pattern with one more item has the same support. The extra item can be at the end
//! (a forward extension) or before or between the items (a backward extension). All frequent
//! patterns are in the map, so each check is one lookup.

use std::collections::HashSet;

use crate::procedures::prefix_span::Patterns;

pub(crate) fn closed_patterns(patterns: &Patterns) -> Vec<&[u32]> {
    let mut not_closed: HashSet<Vec<u32>> = HashSet::new();
    let mut shorter = Vec::new();
    for (pattern, stats) in patterns {
        for removed in 0..pattern.len() {
            shorter.clear();
            shorter.extend(
                pattern
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| *position != removed)
                    .map(|(_, item)| *item),
            );
            if patterns
                .get(&shorter)
                .is_some_and(|shorter_stats| shorter_stats.support == stats.support)
            {
                not_closed.insert(shorter.clone());
            }
        }
    }
    patterns
        .keys()
        .filter(|pattern| !not_closed.contains(*pattern))
        .map(Vec::as_slice)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procedures::prefix_span::PatternStats;

    fn stats(support: u32) -> PatternStats {
        PatternStats {
            support,
            distinct_days: 2,
        }
    }

    #[test]
    fn sub_patterns_with_the_same_support_are_not_closed() {
        let patterns: Patterns = [
            (vec![1], stats(5)),
            (vec![2], stats(4)),
            (vec![3], stats(4)),
            (vec![1, 2], stats(4)),
            (vec![1, 3], stats(4)),
            (vec![2, 3], stats(4)),
            (vec![1, 2, 3], stats(4)),
        ]
        .into_iter()
        .collect();
        let mut closed = closed_patterns(&patterns);
        closed.sort_unstable();
        assert_eq!(closed, [&[1][..], &[1, 2, 3]]);
    }
}
