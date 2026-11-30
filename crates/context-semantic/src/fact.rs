use serde::{Deserialize, Serialize};

use crate::entity::EntityName;

/// The closed set of predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Predicate {
    /// The project's key file names this variable; the value is `empty` or `set`.
    UsesEnvironmentVariable,
    /// The project holds this file.
    HasFile,
    /// The work of this project took the user to this site.
    VisitsSite,
    /// The project's screen text names this issue.
    MentionsIssue,
    /// The user or an agent said this about the project, through `remember`.
    Note,
}

impl Predicate {
    pub const fn name(self) -> &'static str {
        match self {
            Self::UsesEnvironmentVariable => "uses_env_var",
            Self::HasFile => "has_file",
            Self::VisitsSite => "visits_site",
            Self::MentionsIssue => "mentions_issue",
            Self::Note => "note",
        }
    }

    /// A functional predicate holds one value at a time for each subject and object: a new
    /// value ends the old fact. The others only add evidence.
    pub const fn is_functional(self) -> bool {
        matches!(self, Self::UsesEnvironmentVariable)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FactObject {
    Entity(EntityName),
    Value(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub subject: EntityName,
    pub predicate: Predicate,
    pub object: FactObject,
    /// For a functional predicate, the value that the object has now.
    pub value: Option<String>,
    pub confidence: f32,
}
