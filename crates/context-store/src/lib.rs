//! Everything the engine keeps: one SQLCipher database for events, segments, episodes and the
//! text seen on screen, with FTS5 over the text, written by one thread in coalesced
//! transactions and read by anyone with the key. The key lives beside the database, readable by
//! the owner only, and is the only thing that opens it.

mod branches;
pub use branches::BranchLine;
mod deletion;
mod key;
mod memory;
mod migrations;
mod private;
mod queries;
mod store;
mod writer;

pub use key::{KEY_FILE, KeyError, load_or_create_key};
pub use memory::actions::ActionRow;
pub use memory::preferences::{Preference, SuggestionOutcome};
pub use memory::procedures::ProcedureRow;
pub use memory::semantic::{FactRow, LearnOutcome};
pub use queries::{EventRow, ForgetOutcome, ResumePoint, SegmentRow, TextHit, TextLine};
pub use store::{DATABASE_FILE, Store, StoreError};
pub use writer::{Write, WriteHandle, Writer};
