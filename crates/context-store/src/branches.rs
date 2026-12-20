use crate::{Store, StoreError};
use context_core::{SegmentId, TimeRange, Timestamp};
use rusqlite::params;

#[derive(Debug, PartialEq, Eq)]
pub struct BranchLine {
    pub segment: SegmentId,
    pub observed: Timestamp,
    pub branch: Option<String>,
}

fn parse(text: &str) -> Option<Option<&str>> {
    if let Some(name) = text.strip_prefix("On branch ") {
        return (!name.is_empty()
            && name.len() <= 64
            && name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
            && !name.contains("..")
            && !name.contains("//")
            && !name.ends_with(['.', '/']))
        .then_some(Some(name));
    }
    let hash = text.strip_prefix("HEAD detached at ")?;
    ((7..=64).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(None)
}

impl Store {
    /// Return timestamped terminal readings. Refuse an incomplete or malformed set.
    ///
    /// # Errors
    ///
    /// Returns a database error if the query cannot finish.
    pub fn branch_history(
        &self,
        terminal: &str,
        range: TimeRange,
    ) -> Result<Option<Vec<BranchLine>>, StoreError> {
        let mut statement = self.connection().prepare_cached(
            "SELECT l.segment_id, CASE WHEN l.t_last < ?3 THEN l.t_last ELSE l.t_first END AS observed, l.text
             FROM text_lines l JOIN segments s ON l.segment_id=s.id JOIN apps a ON a.id=s.app_id
             WHERE a.app_id=?1 COLLATE NOCASE AND l.source='a11y'
               AND s.t_start < ?3 AND s.t_end > ?2
               AND ((l.t_first>=?2 AND l.t_first<?3) OR (l.t_last>=?2 AND l.t_last<?3))
               AND (l.text GLOB 'On branch *' OR l.text GLOB 'HEAD detached *')
             ORDER BY observed DESC,l.id DESC LIMIT 65")?;
        let mut rows = statement.query(params![terminal, range.start.0, range.end.0])?;
        let mut observations = Vec::new();
        while let Some(row) = rows.next()? {
            let text: String = row.get(2)?;
            let Some(branch) = parse(&text) else {
                return Ok(None);
            };
            if observations.len() == 64 {
                return Ok(None);
            }
            observations.push(BranchLine {
                segment: SegmentId(row.get::<_, i64>(0)?.unsigned_abs()),
                observed: Timestamp(row.get(1)?),
                branch: branch.map(str::to_owned),
            });
        }
        Ok(Some(observations))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labeled_status_lines() {
        for index in 0..40 {
            let name = format!("feature/x-{index}");
            assert_eq!(
                parse(&format!("On branch {name}")),
                Some(Some(name.as_str()))
            );
            assert_eq!(parse(&format!("echo On branch {name}")), None);
            assert_eq!(parse(&format!("({name}) user@host$")), None);
            assert_eq!(parse(&format!("On branch {name}\nrun command")), None);
            assert_eq!(parse(&format!("HEAD detached at {index:07x}")), Some(None));
        }
    }
}
