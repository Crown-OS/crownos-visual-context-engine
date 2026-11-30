//! What the user picked and dismissed, as a Beta(α, β) for each action in each context, with a
//! half-life of 30 days, as docs/03 §8.2 and docs/09 §25.4 say.

use context_core::{Micros, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::StoreError;

const HALF_LIFE: Micros = Micros::from_secs(30 * 24 * 60 * 60);
const HIDE_AFTER_DISMISSAL: Micros = Micros::from_secs(24 * 60 * 60);
/// After this many dismissals in a row, the action stays hidden in its context.
const DISMISSALS_TO_HIDE: i64 = 3;
const PRIOR: f64 = 1.0;

/// What happened to one suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionOutcome {
    Picked,
    Dismissed,
    /// Shown, and the user did something else.
    Ignored,
    /// Picked, and then the task was cancelled or undone.
    Cancelled,
}

impl SuggestionOutcome {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "picked" => Some(Self::Picked),
            "dismissed" => Some(Self::Dismissed),
            "ignored" => Some(Self::Ignored),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// How much the user wants an action in a context, now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preference {
    /// The mean of the decayed Beta: 0.5 when nothing is known.
    pub mean: f64,
    pub hidden: bool,
    pub evidence: f64,
}

#[derive(Debug, Clone, Copy)]
struct Counts {
    alpha: f64,
    beta: f64,
    dismissals: i64,
    hidden_until: Option<i64>,
    updated: Timestamp,
}

impl Counts {
    /// The counts at `now`: what was learned fades toward the prior.
    fn at(self, now: Timestamp) -> Self {
        let age = (now.0 - self.updated.0).max(0) as f64;
        let keep = 0.5_f64.powf(age / HALF_LIFE.0 as f64);
        Self {
            alpha: PRIOR + (self.alpha - PRIOR) * keep,
            beta: PRIOR + (self.beta - PRIOR) * keep,
            updated: now,
            ..self
        }
    }

    fn preference(self, now: Timestamp) -> Preference {
        let counts = self.at(now);
        Preference {
            mean: counts.alpha / (counts.alpha + counts.beta),
            hidden: counts.hidden_until.is_some_and(|until| until > now.0),
            evidence: counts.alpha + counts.beta - 2.0 * PRIOR,
        }
    }
}

fn counts(
    connection: &Connection,
    action: &str,
    context_key: &str,
) -> Result<Option<Counts>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT alpha, beta, dismissals, hidden_until, updated FROM preferences
             WHERE action = ?1 AND context_key = ?2",
            params![action, context_key],
            |row| {
                Ok(Counts {
                    alpha: row.get(0)?,
                    beta: row.get(1)?,
                    dismissals: row.get(2)?,
                    hidden_until: row.get(3)?,
                    updated: Timestamp(row.get(4)?),
                })
            },
        )
        .optional()?)
}

pub(crate) fn record_outcome(
    connection: &Connection,
    action: &str,
    context_key: &str,
    outcome: SuggestionOutcome,
    now: Timestamp,
) -> Result<(), StoreError> {
    let mut counts = counts(connection, action, context_key)?.map_or(
        Counts {
            alpha: PRIOR,
            beta: PRIOR,
            dismissals: 0,
            hidden_until: None,
            updated: now,
        },
        |counts| counts.at(now),
    );
    match outcome {
        SuggestionOutcome::Picked => {
            counts.alpha += 1.0;
            counts.dismissals = 0;
            counts.hidden_until = None;
        }
        SuggestionOutcome::Dismissed => {
            counts.beta += 1.0;
            counts.dismissals += 1;
            counts.hidden_until = Some(if counts.dismissals >= DISMISSALS_TO_HIDE {
                i64::MAX
            } else {
                now.plus(HIDE_AFTER_DISMISSAL).0
            });
        }
        SuggestionOutcome::Ignored => counts.beta += 0.25,
        SuggestionOutcome::Cancelled => counts.beta += 2.0,
    }
    connection.execute(
        "INSERT INTO preferences(action, context_key, alpha, beta, dismissals, hidden_until, updated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(action, context_key) DO UPDATE SET alpha = excluded.alpha,
            beta = excluded.beta, dismissals = excluded.dismissals,
            hidden_until = excluded.hidden_until, updated = excluded.updated",
        params![
            action,
            context_key,
            counts.alpha,
            counts.beta,
            counts.dismissals,
            counts.hidden_until,
            now.0
        ],
    )?;
    Ok(())
}

/// The preferences of every action known in `context_key`, now.
pub(crate) fn preferences_in(
    connection: &Connection,
    context_key: &str,
    now: Timestamp,
) -> Result<Vec<(String, Preference)>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT action, alpha, beta, dismissals, hidden_until, updated FROM preferences
         WHERE context_key = ?1",
    )?;
    let rows = statement
        .query_map([context_key], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Counts {
                    alpha: row.get(1)?,
                    beta: row.get(2)?,
                    dismissals: row.get(3)?,
                    hidden_until: row.get(4)?,
                    updated: Timestamp(row.get(5)?),
                },
            ))
        })?
        .map(|row| row.map(|(action, counts)| (action, counts.preference(now))))
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
