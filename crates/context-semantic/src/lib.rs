//! What the engine learns from a closed segment as entities and facts, by deterministic rules:
//! the project, the file, the site, the environment variable names of a key file and the issue
//! keys on screen. Each rule reads only what the policy already kept, so a value that the
//! policy replaced with `<secret>` never becomes a memory. Models that extract more come later
//! and write through the same types.

mod entity;
mod extract;
mod fact;
mod normalize;

pub use entity::{EntityKind, EntityName};
pub use extract::{Learned, learn};
pub use fact::{Fact, FactObject, Predicate};
pub use normalize::normalized_name;
