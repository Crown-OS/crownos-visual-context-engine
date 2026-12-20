//! Encrypted history, search and deletion. Legacy stores use a local key file.
//! Private generations require an explicit passphrase.

mod branches;
pub use branches::BranchLine;
mod deletion;
mod key;
mod memory;
mod migrations;
mod private;
mod queries;
mod store;
mod transfer;
mod writer;

pub use key::{KEY_FILE, KeyError, load_or_create_key};
pub use memory::actions::ActionRow;
pub use memory::preferences::{Preference, SuggestionOutcome};
pub use memory::procedures::ProcedureRow;
pub use memory::semantic::{FactRow, LearnOutcome};
pub use queries::{EventRow, ForgetOutcome, ResumePoint, SegmentRow, TextHit, TextLine};
pub use store::{DATABASE_FILE, Store, StoreError};
pub use writer::{Write, WriteHandle, Writer};
