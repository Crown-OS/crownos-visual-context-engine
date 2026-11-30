use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::model::slot_set::SlotSet;

const EMPTY: u32 = u32::MAX;
/// A full table evicts this fraction of its contexts at once, so the cost of the sort is
/// shared by many inserts.
const EVICTION_DIVISOR: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContextEntry {
    key: u64,
    slots: SlotSet,
}

/// The contexts of E1, E2 and E5: dense entries and an open-addressing index (linear probing,
/// load factor at most 0.5) keyed by the u64 context hash. When it is full, it evicts the
/// contexts with the lowest mass.
#[derive(Debug, Clone)]
pub(crate) struct ContextTable {
    entries: Vec<ContextEntry>,
    index: Vec<u32>,
    capacity: usize,
}

impl ContextTable {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.clamp(1, EMPTY as usize - 1);
        Self {
            entries: Vec::with_capacity(capacity),
            index: vec![EMPTY; (capacity * 2).next_power_of_two()],
            capacity,
        }
    }

    pub(crate) const fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn get(&self, key: u64) -> Option<&SlotSet> {
        let entry = self.find(key).ok()?;
        self.entries.get(entry).map(|entry| &entry.slots)
    }

    pub(crate) fn get_or_insert(&mut self, key: u64) -> Option<&mut SlotSet> {
        let entry = match self.find(key) {
            Ok(entry) => entry,
            Err(mut position) => {
                if self.entries.len() >= self.capacity {
                    self.evict_lowest_mass();
                    position = self.find(key).err()?;
                }
                let entry = self.entries.len();
                *self.index.get_mut(position)? = u32::try_from(entry).ok()?;
                self.entries.push(ContextEntry {
                    key,
                    slots: SlotSet::default(),
                });
                entry
            }
        };
        self.entries.get_mut(entry).map(|entry| &mut entry.slots)
    }

    pub(crate) fn scale_all(&mut self, factor: f32) {
        for entry in &mut self.entries {
            entry.slots.scale(factor);
        }
    }

    pub(crate) const fn memory_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<ContextEntry>() + self.index.len() * size_of::<u32>()
    }

    fn home(&self, key: u64) -> usize {
        let mask = self.index.len() - 1;
        usize::try_from((key >> 32) ^ key).unwrap_or_default() & mask
    }

    /// `Ok(entry)` when `key` is present, else `Err(index position)` of the free slot for it.
    fn find(&self, key: u64) -> Result<usize, usize> {
        let mask = self.index.len() - 1;
        let mut position = self.home(key);
        for _ in 0..self.index.len() {
            match self.index.get(position) {
                Some(&EMPTY) | None => return Err(position),
                Some(&entry) => {
                    let entry = entry as usize;
                    if self
                        .entries
                        .get(entry)
                        .is_some_and(|stored| stored.key == key)
                    {
                        return Ok(entry);
                    }
                }
            }
            position = (position + 1) & mask;
        }
        Err(position)
    }

    fn evict_lowest_mass(&mut self) {
        let evict_count = (self.capacity / EVICTION_DIVISOR).max(1);
        let mut ranked: Vec<(f32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .map(|(entry, stored)| (stored.slots.total(), entry))
            .collect();
        ranked.select_nth_unstable_by(evict_count - 1, |left, right| left.0.total_cmp(&right.0));
        let mut evicted = vec![false; self.entries.len()];
        for (_, entry) in ranked.iter().take(evict_count) {
            if let Some(flag) = evicted.get_mut(*entry) {
                *flag = true;
            }
        }
        let mut flags = evicted.into_iter();
        self.entries.retain(|_| !flags.next().unwrap_or(false));
        self.rebuild_index();
    }

    fn rebuild_index(&mut self) {
        self.index.fill(EMPTY);
        for entry in 0..self.entries.len() {
            let Some(key) = self.entries.get(entry).map(|stored| stored.key) else {
                continue;
            };
            if let Err(position) = self.find(key)
                && let (Some(slot), Ok(entry)) =
                    (self.index.get_mut(position), u32::try_from(entry))
            {
                *slot = entry;
            }
        }
    }

    fn from_entries(capacity: usize, mut entries: Vec<ContextEntry>) -> Option<Self> {
        if entries.len() > capacity {
            return None;
        }
        let mut table = Self::with_capacity(capacity);
        entries.reserve_exact(table.capacity.saturating_sub(entries.len()));
        table.entries = entries;
        table.rebuild_index();
        Some(table)
    }
}

impl Serialize for ContextTable {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (self.capacity, &self.entries).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContextTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (capacity, entries) = <(usize, Vec<ContextEntry>)>::deserialize(deserializer)?;
        Self::from_entries(capacity, entries).ok_or_else(|| {
            serde::de::Error::custom("the context table has more entries than its capacity")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::context_hash::mix;

    fn add(table: &mut ContextTable, key: u64, symbol: u16, mass: f32) {
        if let Some(slots) = table.get_or_insert(key) {
            slots.add(symbol, mass);
        }
    }

    #[test]
    fn contexts_are_found_again() {
        let mut table = ContextTable::with_capacity(64);
        for key in 0..40u64 {
            add(&mut table, mix(0, key), 1, 1.0);
        }
        add(&mut table, mix(0, 7), 2, 1.0);
        assert_eq!(table.len(), 40);
        assert_eq!(table.get(mix(0, 7)).map(SlotSet::occupied), Some(2));
        assert!(table.get(mix(0, 99)).is_none());
    }

    #[test]
    fn a_full_table_evicts_the_lightest_contexts() {
        let mut table = ContextTable::with_capacity(32);
        for key in 0..32u64 {
            add(&mut table, mix(0, key), 1, 1.0 + key as f32);
        }
        add(&mut table, mix(0, 1000), 1, 100.0);
        assert!(table.len() <= 32);
        assert!(table.get(mix(0, 0)).is_none());
        assert!(table.get(mix(0, 31)).is_some());
        assert!(table.get(mix(0, 1000)).is_some());
    }

    #[test]
    fn the_index_is_rebuilt_from_entries() {
        let mut table = ContextTable::with_capacity(16);
        add(&mut table, 5, 3, 2.0);
        add(&mut table, 21, 4, 1.0);
        let restored = ContextTable::from_entries(16, table.entries.clone());
        assert_eq!(
            restored.as_ref().and_then(|table| table.get(21)),
            table.get(21)
        );
        assert!(ContextTable::from_entries(1, table.entries).is_none());
    }
}
