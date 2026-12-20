//! Entities and facts. An entity is matched on its kind and normalized alias, so "web" the
//! project and "web" the site stay two. A functional fact ends when a new value comes; other
//! facts grow more sure with each new piece of evidence (noisy-OR, docs/03 §8.3).

use std::collections::BTreeMap;

use context_core::{Segment, SegmentId, TextSource, Timestamp};
use context_semantic::{EntityName, Fact, FactObject, Predicate, learn};
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::StoreError;

const RULE_SOURCE: &str = "rule";
const MAX_CONFIDENCE: f64 = 0.99;

/// What one closed segment added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LearnOutcome {
    pub entities: u32,
    pub facts: u32,
}

/// A live fact about a subject, for the context pack.
#[derive(Debug, Clone, PartialEq)]
pub struct FactRow {
    pub predicate: String,
    pub object: String,
    pub value: Option<String>,
    pub confidence: f64,
    pub recorded_at: Timestamp,
}

pub(crate) fn learn_from_segment(
    connection: &Connection,
    segment: &Segment,
) -> Result<LearnOutcome, StoreError> {
    let id = segment.id.0 as i64;
    if !connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM segments WHERE id=?1)",
        [id],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(LearnOutcome {
            entities: 0,
            facts: 0,
        });
    }
    let lines = segment_lines(connection, segment.id)?;
    let learned = learn(
        segment,
        lines.iter().map(|(source, text)| (*source, text.as_str())),
    );
    let t = segment.range.end;
    let mut ids = BTreeMap::new();
    for entity in &learned.entities {
        let id = upsert_entity(connection, entity, t)?;
        connection
            .prepare_cached("INSERT INTO mentions(entity_id, segment_id, t) VALUES (?1, ?2, ?3)")?
            .execute(params![id, segment.id.0 as i64, t.0])?;
        ids.insert(entity.clone(), id);
    }
    for fact in &learned.facts {
        let fact_id = record_fact(connection, &ids, fact, t)?;
        connection.execute("INSERT INTO evidence(memory_kind,memory_id,source_kind,source_id,t) VALUES ('fact',?1,'segment',?2,?3)",params![fact_id,id.to_string(),t.0])?;
    }
    Ok(LearnOutcome {
        entities: u32::try_from(learned.entities.len()).unwrap_or(u32::MAX),
        facts: u32::try_from(learned.facts.len()).unwrap_or(u32::MAX),
    })
}

fn segment_lines(
    connection: &Connection,
    segment: SegmentId,
) -> Result<Vec<(TextSource, String)>, StoreError> {
    let mut statement =
        connection.prepare_cached("SELECT source, text FROM text_lines WHERE segment_id = ?1")?;
    let rows = statement
        .query_map([segment.0 as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .filter_map(|row| match row {
            Ok((source, text)) => source_of(&source).map(|source| Ok((source, text))),
            Err(error) => Some(Err(error)),
        })
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

fn source_of(name: &str) -> Option<TextSource> {
    [
        TextSource::CrownUi,
        TextSource::Accessibility,
        TextSource::Ocr,
        TextSource::Vision,
        TextSource::KeyFile,
    ]
    .into_iter()
    .find(|source| crate::queries::source_name(*source) == name)
}

pub(crate) fn upsert_entity(
    connection: &Connection,
    entity: &EntityName,
    t: Timestamp,
) -> Result<i64, StoreError> {
    let alias = entity.alias_key();
    let known: Option<i64> = connection
        .prepare_cached(
            "SELECT e.id FROM entity_aliases a JOIN entities e ON e.id = a.entity_id
             WHERE a.alias_norm = ?1 AND e.kind = ?2 AND e.merged_into IS NULL LIMIT 1",
        )?
        .query_row(params![alias, entity.kind.name()], |row| row.get(0))
        .optional()?;
    if let Some(id) = known {
        connection
            .prepare_cached(
                "UPDATE entities SET last_seen = MAX(last_seen, ?2),
                    mention_count = mention_count + 1 WHERE id = ?1",
            )?
            .execute(params![id, t.0])?;
        return Ok(id);
    }
    connection
        .prepare_cached(
            "INSERT INTO entities(kind, name, first_seen, last_seen, mention_count)
             VALUES (?1, ?2, ?3, ?3, 1)",
        )?
        .execute(params![entity.kind.name(), entity.name, t.0])?;
    let id = connection.last_insert_rowid();
    connection
        .prepare_cached(
            "INSERT INTO entity_aliases(entity_id, alias, alias_norm, source) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![id, entity.name, alias, RULE_SOURCE])?;
    Ok(id)
}

pub(crate) fn record_fact(
    connection: &Connection,
    ids: &BTreeMap<EntityName, i64>,
    fact: &Fact,
    t: Timestamp,
) -> Result<i64, StoreError> {
    let subject = match ids.get(&fact.subject) {
        Some(id) => *id,
        None => upsert_entity(connection, &fact.subject, t)?,
    };
    let (object_id, object_value) = match &fact.object {
        FactObject::Entity(object) => (
            Some(match ids.get(object) {
                Some(id) => *id,
                None => upsert_entity(connection, object, t)?,
            }),
            fact.value.clone(),
        ),
        FactObject::Value(value) => (None, Some(value.clone())),
    };
    let live: Option<(i64, Option<String>, f64)> = connection
        .prepare_cached(
            "SELECT id, object_value, confidence FROM facts
             WHERE subject_id = ?1 AND predicate = ?2 AND object_id IS ?3
               AND (?4 OR object_value IS ?5) AND expired_at IS NULL LIMIT 1",
        )?
        .query_row(
            params![
                subject,
                fact.predicate.name(),
                object_id,
                fact.predicate.is_functional(),
                object_value
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let confidence = f64::from(fact.confidence);
    match live {
        Some((id, value, known)) if value == object_value => {
            let combined = (1.0 - (1.0 - known) * (1.0 - confidence)).min(MAX_CONFIDENCE);
            connection.execute(
                "UPDATE facts SET confidence = ?2 WHERE id = ?1",
                params![id, combined],
            )?;
            return Ok(id);
        }
        Some((id, _, _)) => {
            connection.execute(
                "UPDATE facts SET valid_to = ?2, expired_at = ?2 WHERE id = ?1",
                params![id, t.0],
            )?;
        }
        None => {}
    }
    connection.execute(
        "INSERT INTO facts(subject_id, predicate, object_id, object_value, valid_from,
                           recorded_at, confidence)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
        params![
            subject,
            fact.predicate.name(),
            object_id,
            object_value,
            t.0,
            confidence
        ],
    )?;
    Ok(connection.last_insert_rowid())
}

/// The live facts whose subject is `subject`, most sure first.
pub(crate) fn facts_about(
    connection: &Connection,
    subject: &EntityName,
    limit: u32,
) -> Result<Vec<FactRow>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT f.predicate, COALESCE(o.name, f.object_value, ''), f.object_value, f.confidence,
                f.recorded_at
         FROM facts f
         JOIN entities s ON s.id = f.subject_id
         JOIN entity_aliases a ON a.entity_id = s.id
         LEFT JOIN entities o ON o.id = f.object_id
         WHERE a.alias_norm = ?1 AND s.kind = ?2 AND f.expired_at IS NULL
         ORDER BY f.confidence DESC, f.recorded_at DESC LIMIT ?3",
    )?;
    let rows = statement
        .query_map(
            params![subject.alias_key(), subject.kind.name(), limit],
            |row| {
                Ok(FactRow {
                    predicate: row.get(0)?,
                    object: row.get(1)?,
                    value: row.get::<_, Option<String>>(2)?,
                    confidence: row.get(3)?,
                    recorded_at: Timestamp(row.get(4)?),
                })
            },
        )?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// A fact that the user or an agent asserted through `remember`, about a project.
pub(crate) fn note(
    connection: &Connection,
    project: &EntityName,
    text: &str,
    t: Timestamp,
) -> Result<i64, StoreError> {
    let fact = Fact {
        subject: project.clone(),
        predicate: Predicate::Note,
        object: FactObject::Value(text.to_owned()),
        value: None,
        confidence: 1.0,
    };
    record_fact(connection, &BTreeMap::new(), &fact, t)
}
