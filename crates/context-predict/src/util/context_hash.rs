//! Context keys for the context table. Snapshots keep the keys, so this function must not
//! change between versions.

use context_core::ActionSymbol;

/// Mixes `value` into `seed` with the SplitMix64 finaliser.
pub(crate) const fn mix(seed: u64, value: u64) -> u64 {
    let mut state = seed.rotate_left(23) ^ value;
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    state = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    state = (state ^ (state >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    state ^ (state >> 31)
}

/// The keys of the contexts that end with the newest symbols: item `n` is the key of the
/// last `n + 1` symbols. `newest_first` gives the symbols from the newest to the oldest.
pub(crate) fn suffix_keys<'a>(
    salt: u64,
    newest_first: impl Iterator<Item = &'a ActionSymbol>,
) -> impl Iterator<Item = u64> {
    newest_first.scan(salt, |key, symbol| {
        *key = mix(*key, u64::from(symbol.0));
        Some(*key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_keys_grow_one_symbol_at_a_time() {
        let history = [ActionSymbol(3), ActionSymbol(9)];
        let keys: Vec<u64> = suffix_keys(7, history.iter()).collect();
        assert_eq!(keys, [mix(7, 3), mix(mix(7, 3), 9)]);
    }

    #[test]
    fn order_of_symbols_changes_the_key() {
        assert_ne!(mix(mix(1, 2), 3), mix(mix(1, 3), 2));
        assert_ne!(mix(1, 2), mix(2, 2));
    }
}
