//! Search over segment vectors without a database extension. Each vector is kept twice: as one
//! bit for each dimension (the sign), 32 bytes for 256 dimensions, and as int8 with a scale.
//! A query scans the bits by Hamming distance, then rescores the best few hundred with int8.
//! At 10⁵ segments the bits take 3.2 MB and the scan takes about a millisecond, so the
//! sqlite-vec extension is not needed (docs/09 §25.2).

mod codes;
mod fusion;
mod index;

pub use codes::{BitCode, Int8Code, QuantizeError, quantize};
pub use fusion::reciprocal_rank_fusion;
pub use index::{BitIndex, Neighbour, rescore};
