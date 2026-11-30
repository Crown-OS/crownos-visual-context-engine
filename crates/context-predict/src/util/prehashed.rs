use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};

/// A hasher for keys that are already well-mixed hashes, such as context keys.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PrehashedState;

#[derive(Debug, Default)]
pub(crate) struct PrehashedHasher(u64);

impl BuildHasher for PrehashedState {
    type Hasher = PrehashedHasher;

    fn build_hasher(&self) -> PrehashedHasher {
        PrehashedHasher::default()
    }
}

impl Hasher for PrehashedHasher {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(*byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub(crate) type PrehashedSet = HashSet<u64, PrehashedState>;
