use serde::{Deserialize, Serialize};

use crate::normalize::normalized_name;

/// The closed set of entity kinds. A closed set keeps a small model from inventing near copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntityKind {
    Project,
    File,
    Site,
    EnvironmentVariable,
    Issue,
}

impl EntityKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::File => "file",
            Self::Site => "site",
            Self::EnvironmentVariable => "env_var",
            Self::Issue => "issue",
        }
    }
}

/// An entity as a rule names it, before it is matched with what the store knows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityName {
    pub kind: EntityKind,
    pub name: String,
}

impl EntityName {
    pub fn new(kind: EntityKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
        }
    }

    /// The key that the store matches aliases on.
    pub fn alias_key(&self) -> String {
        normalized_name(&self.name)
    }
}
