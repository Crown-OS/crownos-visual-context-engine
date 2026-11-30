use std::collections::BTreeSet;
use std::sync::LazyLock;

use context_core::{DocKey, Segment, TextSource};
use regex::Regex;

use crate::entity::{EntityKind, EntityName};
use crate::fact::{Fact, FactObject, Predicate};

/// What the policy leaves of an assignment in a key file: `NAME=<secret>`, `NAME=<empty>` or
/// `NAME=`.
static KEY_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<name>[A-Za-z_][A-Za-z0-9_.\-]*)=(?:(?P<value><secret>)|<empty>)?$")
        .unwrap_or_else(|_| unreachable_pattern())
});

/// `CROWN-412`, `OPS-7`: a project key in capitals, a hyphen and a number.
static ISSUE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[A-Z][A-Z0-9]{1,9}-[0-9]{1,6}\b").unwrap_or_else(|_| unreachable_pattern())
});

fn unreachable_pattern() -> Regex {
    Regex::new("$^").unwrap_or_else(|_| unreachable!())
}

/// Rules that read what people type or what a page shows are less sure than rules that read
/// what the compositor or the file system says.
const SURE: f32 = 0.95;
const SCREEN_TEXT: f32 = 0.7;
const MAX_ISSUES_PER_SEGMENT: usize = 16;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Learned {
    /// Every entity the segment mentions, for the mentions table.
    pub entities: BTreeSet<EntityName>,
    pub facts: Vec<Fact>,
}

/// What `segment` teaches, from its locators and the text kept for it, as `(source, line)`.
pub fn learn<'a>(
    segment: &Segment,
    lines: impl IntoIterator<Item = (TextSource, &'a str)>,
) -> Learned {
    let mut learned = Learned::default();
    let project = segment
        .cwd
        .as_deref()
        .and_then(last_component)
        .map(|name| EntityName::new(EntityKind::Project, name));
    if let Some(project) = &project {
        learned.entities.insert(project.clone());
    }
    if let DocKey::File(path) = &segment.doc_key {
        let file = EntityName::new(EntityKind::File, path.clone());
        learned.entities.insert(file.clone());
        if let Some(project) = &project {
            learned.relate(project, Predicate::HasFile, file, None, SURE);
        }
    }
    if let Some(host) = segment.url.as_deref().and_then(host_of) {
        let site = EntityName::new(EntityKind::Site, host);
        learned.entities.insert(site.clone());
        if let Some(project) = &project {
            learned.relate(project, Predicate::VisitsSite, site, None, SURE);
        }
    }
    let mut issues = 0;
    for (source, line) in lines {
        if source == TextSource::KeyFile
            && let Some(captures) = KEY_NAME.captures(line)
            && let Some(name) = captures.name("name")
        {
            let variable = EntityName::new(EntityKind::EnvironmentVariable, name.as_str());
            learned.entities.insert(variable.clone());
            let state = if captures.name("value").is_some() {
                "set"
            } else {
                "empty"
            };
            if let Some(project) = &project {
                learned.relate(
                    project,
                    Predicate::UsesEnvironmentVariable,
                    variable,
                    Some(state),
                    SURE,
                );
            }
            continue;
        }
        for issue in ISSUE_KEY.find_iter(line) {
            if issues == MAX_ISSUES_PER_SEGMENT {
                break;
            }
            issues += 1;
            let issue = EntityName::new(EntityKind::Issue, issue.as_str());
            learned.entities.insert(issue.clone());
            if let Some(project) = &project {
                learned.relate(project, Predicate::MentionsIssue, issue, None, SCREEN_TEXT);
            }
        }
    }
    learned
}

impl Learned {
    fn relate(
        &mut self,
        subject: &EntityName,
        predicate: Predicate,
        object: EntityName,
        value: Option<&str>,
        confidence: f32,
    ) {
        let fact = Fact {
            subject: subject.clone(),
            predicate,
            object: FactObject::Entity(object),
            value: value.map(str::to_owned),
            confidence,
        };
        if !self.facts.contains(&fact) {
            self.facts.push(fact);
        }
    }
}

fn last_component(path: &str) -> Option<&str> {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use context_core::{
        ActivityLabel, InputProfile, Micros, SegmentId, SegmentState, TimeRange, Timestamp,
    };

    use super::*;

    fn segment(doc_key: DocKey, cwd: Option<&str>, url: Option<&str>) -> Segment {
        Segment {
            id: SegmentId(1),
            episode: None,
            app_key: "code".into(),
            doc_key,
            title: String::new(),
            url: url.map(str::to_owned),
            file_path: None,
            cwd: cwd.map(str::to_owned),
            project: None,
            range: TimeRange::new(Timestamp(0), Timestamp::from_secs(60)),
            active: Micros::from_secs(60),
            input: InputProfile::default(),
            label: ActivityLabel::Coding,
            label_confidence: 0.9,
            importance: 0.5,
            text_coverage: 0.0,
            summary: None,
            state: SegmentState::Closed,
        }
    }

    #[test]
    fn a_key_file_teaches_its_variable_names_and_states() {
        let learned = learn(
            &segment(
                DocKey::File("/home/u/web/.env".into()),
                Some("/home/u/web"),
                None,
            ),
            [
                (TextSource::KeyFile, "OPENAI_API_KEY=<secret>"),
                (TextSource::KeyFile, "NVIDIA_NIM_API_KEY=<empty>"),
            ],
        );
        let states: Vec<(&str, Option<&str>)> = learned
            .facts
            .iter()
            .filter(|fact| fact.predicate == Predicate::UsesEnvironmentVariable)
            .map(|fact| match &fact.object {
                FactObject::Entity(entity) => (entity.name.as_str(), fact.value.as_deref()),
                FactObject::Value(_) => panic!("a variable is an entity"),
            })
            .collect();
        assert_eq!(
            states,
            [
                ("OPENAI_API_KEY", Some("set")),
                ("NVIDIA_NIM_API_KEY", Some("empty"))
            ]
        );
        assert!(
            learned
                .entities
                .contains(&EntityName::new(EntityKind::Project, "web"))
        );
    }

    #[test]
    fn screen_text_is_not_read_as_a_key_file() {
        let learned = learn(
            &segment(DocKey::Title("README".into()), Some("/home/u/web"), None),
            [(TextSource::Accessibility, "OPENAI_API_KEY=")],
        );
        assert!(
            learned
                .facts
                .iter()
                .all(|fact| fact.predicate != Predicate::UsesEnvironmentVariable)
        );
    }

    #[test]
    fn sites_and_issues_are_related_to_the_project() {
        let learned = learn(
            &segment(
                DocKey::Url("https://github.com/crown-os/web/pull/7".into()),
                Some("/home/u/web"),
                Some("https://user@github.com:443/crown-os/web/pull/7"),
            ),
            [(TextSource::Ocr, "Fixes CROWN-412 and OPS-7")],
        );
        let objects: Vec<String> = learned
            .facts
            .iter()
            .map(|fact| match &fact.object {
                FactObject::Entity(entity) => entity.name.clone(),
                FactObject::Value(value) => value.clone(),
            })
            .collect();
        assert_eq!(objects, ["github.com", "CROWN-412", "OPS-7"]);
    }
}
