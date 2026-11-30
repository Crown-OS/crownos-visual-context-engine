use serde::{Deserialize, Serialize};

pub(crate) const SLOT_COUNT: usize = 12;

/// The next-symbol counts of one context in [`SLOT_COUNT`] slots, with the replacement rule
/// of Space-Saving (Metwally et al. 2005): a new symbol takes the slot with the lowest mass.
/// Masses are in forward-decay units. A slot with zero mass is empty.
///
/// Unlike Space-Saving, the new symbol does not inherit the mass of the slot. That mass moves
/// to `escape_mass`, so the probabilities are not inflated for the newest symbols, and a
/// context with more symbols than slots gives the right mass to its tail.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SlotSet {
    symbols: [u16; SLOT_COUNT],
    masses: [f32; SLOT_COUNT],
    /// The Witten-Bell type mass: one increment for each event that brought a symbol into the
    /// slots. Plus the mass of the symbols that were pushed out of the slots.
    escape_mass: f32,
}

/// The Witten-Bell (PPM method C) view of one context.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WittenBell {
    /// Multiply a stored mass by this to get the probability of its symbol.
    pub(crate) probability_per_mass: f32,
    /// The probability to go to the lower order.
    pub(crate) escape: f32,
}

impl SlotSet {
    /// Adds `increment` to the slot of `symbol`. A new symbol takes an empty slot, or else the
    /// slot with the lowest mass.
    pub(crate) fn add(&mut self, symbol: u16, increment: f32) {
        let mut lowest_slot = 0;
        let mut lowest_mass = f32::INFINITY;
        for (slot, (stored, mass)) in self.symbols.iter().zip(&mut self.masses).enumerate() {
            if *stored == symbol && *mass > 0.0 {
                *mass += increment;
                return;
            }
            if *mass < lowest_mass {
                lowest_mass = *mass;
                lowest_slot = slot;
            }
        }
        self.escape_mass += increment;
        if let (Some(stored), Some(mass)) = (
            self.symbols.get_mut(lowest_slot),
            self.masses.get_mut(lowest_slot),
        ) {
            *stored = symbol;
            self.escape_mass += *mass;
            *mass = increment;
        }
    }

    pub(crate) fn total(&self) -> f32 {
        self.masses.iter().sum()
    }

    #[cfg(test)]
    pub(crate) fn occupied(&self) -> usize {
        self.masses.iter().filter(|mass| **mass > 0.0).count()
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (u16, f32)> + '_ {
        self.symbols
            .iter()
            .zip(&self.masses)
            .filter(|(_, mass)| **mass > 0.0)
            .map(|(symbol, mass)| (*symbol, *mass))
    }

    pub(crate) fn scale(&mut self, factor: f32) {
        for mass in &mut self.masses {
            *mass *= factor;
        }
        self.escape_mass *= factor;
    }

    /// `None` for an empty context. `escape_prior` is an extra escape pseudo-count, in stored
    /// mass units. Decay scales all masses of a context by the same factor, so without a prior
    /// the view does not depend on the time.
    pub(crate) fn witten_bell(&self, escape_prior: f32) -> Option<WittenBell> {
        let escape = self.escape_mass + escape_prior;
        let denominator = self.total() + escape;
        if !(self.escape_mass > 0.0 && denominator.is_finite()) {
            return None;
        }
        Some(WittenBell {
            probability_per_mass: 1.0 / denominator,
            escape: escape / denominator,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_symbols_accumulate() {
        let mut slots = SlotSet::default();
        slots.add(4, 1.0);
        slots.add(4, 2.0);
        slots.add(9, 1.0);
        assert_eq!(slots.occupied(), 2);
        assert!((slots.total() - 4.0).abs() < 1e-6);
    }

    #[test]
    fn a_full_set_moves_the_lowest_slot_to_the_escape_mass() {
        let mut slots = SlotSet::default();
        for symbol in 0..12u16 {
            slots.add(symbol, f32::from(symbol) + 1.0);
        }
        let escape_before = slots.escape_mass;
        slots.add(100, 0.5);
        let entries: Vec<_> = slots.entries().collect();
        assert_eq!(entries.len(), SLOT_COUNT);
        assert!(entries.contains(&(100, 0.5)));
        assert!(!entries.iter().any(|(symbol, _)| *symbol == 0));
        assert!((slots.escape_mass - escape_before - 1.5).abs() < 1e-6);
    }

    #[test]
    fn witten_bell_is_the_classic_estimate_without_eviction() {
        let mut slots = SlotSet::default();
        for symbol in [1, 1, 1, 2] {
            slots.add(symbol, 1.0);
        }
        let view = slots.witten_bell(0.0);
        assert!(view.is_some());
        let Some(view) = view else { return };
        let sum: f32 = slots
            .entries()
            .map(|(_, mass)| mass * view.probability_per_mass)
            .sum();
        assert!((sum + view.escape - 1.0).abs() < 1e-6);
        assert!((view.escape - 2.0 / 6.0).abs() < 1e-6);
        assert!(SlotSet::default().witten_bell(0.0).is_none());
    }

    #[test]
    fn an_escape_prior_makes_a_context_seen_once_weaker() {
        let mut slots = SlotSet::default();
        slots.add(3, 1.0);
        let plain = slots.witten_bell(0.0).map_or(0.0, |view| view.escape);
        let with_prior = slots.witten_bell(2.0).map_or(0.0, |view| view.escape);
        assert!((plain - 0.5).abs() < 1e-6);
        assert!((with_prior - 0.75).abs() < 1e-6);
    }

    #[test]
    fn a_busy_context_escapes_more_than_its_slot_count_says() {
        let mut slots = SlotSet::default();
        for step in 0..600u16 {
            slots.add(step % 40, 1.0);
        }
        let escape = slots.witten_bell(0.0).map_or(0.0, |view| view.escape);
        assert!(escape > 0.3, "escape {escape}");
    }
}
