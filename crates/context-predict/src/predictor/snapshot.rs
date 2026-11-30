use crate::error::PredictError;
use crate::predictor::Predictor;

/// The first byte of each snapshot. Change it when the stored form changes.
const SNAPSHOT_VERSION: u8 = 1;

impl Predictor {
    /// The full state as one postcard blob, for storage next to working memory. The blob is a
    /// behaviour profile (docs/09 §27.1): store it encrypted.
    pub fn snapshot(&self) -> Result<Vec<u8>, PredictError> {
        Ok(postcard::to_allocvec(&(SNAPSHOT_VERSION, self))?)
    }

    pub fn restore(bytes: &[u8]) -> Result<Self, PredictError> {
        let found = *bytes.first().ok_or(PredictError::EmptySnapshot)?;
        if found != SNAPSHOT_VERSION {
            return Err(PredictError::SnapshotVersion {
                found,
                expected: SNAPSHOT_VERSION,
            });
        }
        let (_, predictor): (u8, Self) = postcard::from_bytes(bytes)?;
        Ok(predictor)
    }
}
