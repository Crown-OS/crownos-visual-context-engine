//! Things that must never become a memory even when they are on screen. The detectors are the
//! shared CrownOS filter, crownos-redact, so the engine, computer use and Suja find the same
//! secrets. What the engine keeps of text that showed one is its own rule, in [`cleaning`].

mod cleaning;

pub use cleaning::clean_secret_lines;
pub use crownos_redact::{
    SECRET_PLACEHOLDER, SecretKind, SecretMatch, find_secrets, is_secret_document,
    redact_text as redact_secrets, secret_names,
};
