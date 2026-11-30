//! Where the experts write their mass: [`CandidateSet`] keeps every candidate for a full
//! distribution, [`TargetMasses`] keeps only the two symbols that an observation needs.

use crate::mixing::LEARNED_EXPERTS;
use crate::model::slot_set::SlotSet;

pub(crate) type Parts = [f32; LEARNED_EXPERTS];

/// Specific symbols are below the wildcard range, so this value never names a candidate.
pub(crate) const NO_SYMBOL: u16 = u16::MAX;
/// More than the largest candidate count: 4 × 12 (E1) + 12 (E2) + 12 (E3) + 50 (E4) + 12 (E5).
const CANDIDATE_SLOTS: usize = 256;

pub(crate) trait MassSink {
    fn add(&mut self, symbol: u16, expert: usize, mass: f32);

    fn parts_of(&self, symbol: u16) -> Option<&Parts>;

    /// Adds the Witten-Bell mass of one context. Returns the escape probability times `carry`.
    fn add_context(
        &mut self,
        expert: usize,
        slots: Option<&SlotSet>,
        escape_prior: f32,
        carry: f32,
    ) -> f32 {
        let Some((slots, view)) =
            slots.and_then(|slots| Some((slots, slots.witten_bell(escape_prior)?)))
        else {
            return carry;
        };
        let scale = carry * view.probability_per_mass;
        for (symbol, mass) in slots.entries() {
            self.add(symbol, expert, mass * scale);
        }
        carry * view.escape
    }
}

/// A small open-addressing set of candidate symbols and the mass of each expert for each.
pub(crate) struct CandidateSet {
    symbols: [u16; CANDIDATE_SLOTS],
    parts: [Parts; CANDIDATE_SLOTS],
    order: [u8; CANDIDATE_SLOTS],
    len: usize,
}

impl CandidateSet {
    pub(crate) const fn new() -> Self {
        Self {
            symbols: [NO_SYMBOL; CANDIDATE_SLOTS],
            parts: [[0.0; LEARNED_EXPERTS]; CANDIDATE_SLOTS],
            order: [0; CANDIDATE_SLOTS],
            len: 0,
        }
    }

    fn home(symbol: u16) -> usize {
        (u32::from(symbol).wrapping_mul(0x9E37_79B1) >> 24) as usize
    }

    fn find(&self, symbol: u16) -> Option<usize> {
        let mut slot = Self::home(symbol);
        for _ in 0..CANDIDATE_SLOTS {
            match self.symbols.get(slot) {
                Some(&stored) if stored == symbol => return Some(slot),
                Some(&NO_SYMBOL) | None => return None,
                Some(_) => slot = (slot + 1) % CANDIDATE_SLOTS,
            }
        }
        None
    }

    fn find_or_insert(&mut self, symbol: u16) -> Option<usize> {
        let mut slot = Self::home(symbol);
        for _ in 0..CANDIDATE_SLOTS {
            match self.symbols.get(slot) {
                Some(&stored) if stored == symbol => return Some(slot),
                Some(&NO_SYMBOL) => {
                    *self.order.get_mut(self.len)? = u8::try_from(slot).ok()?;
                    *self.symbols.get_mut(slot)? = symbol;
                    self.len += 1;
                    return Some(slot);
                }
                _ => slot = (slot + 1) % CANDIDATE_SLOTS,
            }
        }
        None
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (u16, &Parts)> {
        self.order.iter().take(self.len).filter_map(|&slot| {
            let slot = usize::from(slot);
            Some((*self.symbols.get(slot)?, self.parts.get(slot)?))
        })
    }
}

impl MassSink for CandidateSet {
    fn add(&mut self, symbol: u16, expert: usize, mass: f32) {
        let Some(slot) = self.find_or_insert(symbol) else {
            return;
        };
        if let Some(part) = self
            .parts
            .get_mut(slot)
            .and_then(|parts| parts.get_mut(expert))
        {
            *part += mass;
        }
    }

    fn parts_of(&self, symbol: u16) -> Option<&Parts> {
        self.find(symbol).and_then(|slot| self.parts.get(slot))
    }
}

/// The masses of two symbols only: the last action and the observed action.
pub(crate) struct TargetMasses {
    symbols: [u16; 2],
    parts: [Parts; 2],
}

impl TargetMasses {
    pub(crate) const fn new(last: u16, observed: u16) -> Self {
        Self {
            symbols: [last, observed],
            parts: [[0.0; LEARNED_EXPERTS]; 2],
        }
    }
}

impl MassSink for TargetMasses {
    fn add(&mut self, symbol: u16, expert: usize, mass: f32) {
        for (target, parts) in self.symbols.iter().zip(&mut self.parts) {
            if *target == symbol
                && let Some(part) = parts.get_mut(expert)
            {
                *part += mass;
            }
        }
    }

    fn parts_of(&self, symbol: u16) -> Option<&Parts> {
        if symbol == NO_SYMBOL {
            return None;
        }
        self.symbols
            .iter()
            .zip(&self.parts)
            .find(|(target, _)| **target == symbol)
            .map(|(_, parts)| parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_candidate_set_accumulates_per_expert() {
        let mut candidates = CandidateSet::new();
        for symbol in 0..200u16 {
            candidates.add(symbol, 0, 1.0);
        }
        candidates.add(7, 3, 0.5);
        candidates.add(7, 0, 1.0);
        assert_eq!(candidates.len, 200);
        assert_eq!(candidates.parts_of(7), Some(&[2.0, 0.0, 0.0, 0.5, 0.0]));
        assert_eq!(candidates.parts_of(500), None);
        assert_eq!(candidates.iter().count(), 200);
    }

    #[test]
    fn target_masses_keep_only_their_two_symbols() {
        let mut targets = TargetMasses::new(4, 9);
        targets.add(4, 1, 0.25);
        targets.add(9, 2, 0.5);
        targets.add(5, 2, 1.0);
        assert_eq!(targets.parts_of(4), Some(&[0.0, 0.25, 0.0, 0.0, 0.0]));
        assert_eq!(targets.parts_of(9), Some(&[0.0, 0.0, 0.5, 0.0, 0.0]));
        assert_eq!(targets.parts_of(5), None);
        assert_eq!(TargetMasses::new(NO_SYMBOL, 1).parts_of(NO_SYMBOL), None);
    }
}
