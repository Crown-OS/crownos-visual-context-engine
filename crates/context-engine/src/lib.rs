//! What the engine makes of observations, as pure state machines: the timeline merges
//! heartbeats, the segmenter turns attention into [`Segment`]s, the classifier names them, the
//! episode builder chains them, and working memory answers `current_context`. No clocks: every
//! function takes the time it is told, so a day replays in milliseconds. The only I/O reads the
//! file system and `/proc` to find the file and the repository of a document.
//!
//! [`Segment`]: context_core::Segment

mod action_recorder;
mod classifier;
mod correlator;
mod doc_key;
mod editor_file;
mod engine;
mod episodes;
mod heartbeat;
mod importance;
mod page_kind;
mod segmenter;
mod utils;

pub use utils::process_tree::working_directories;
mod working_memory;

pub use action_recorder::ActionRecorder;
pub use classifier::{classify, is_browser};
pub use correlator::{Correlator, Trigger};
pub use doc_key::{canonical_url, derive_doc_key, git_root, normalize_title, terminal_directory};
pub use editor_file::{TitleFile, editor_file, title_file};
pub use engine::{Engine, EngineEvent};
pub use episodes::{EpisodeBuilder, EpisodeEvent};
pub use heartbeat::{Heartbeat, merge_heartbeat};
pub use importance::importance;
pub use page_kind::classify_page;
pub use segmenter::{SegmentEvent, Segmenter, SegmenterConfig};
pub use working_memory::WorkingMemory;
