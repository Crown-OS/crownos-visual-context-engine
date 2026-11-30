#[derive(Debug, thiserror::Error)]
pub enum PredictError {
    #[error("the predictor snapshot could not be encoded or decoded: {0}")]
    Snapshot(#[from] postcard::Error),
    #[error("the predictor snapshot is empty")]
    EmptySnapshot,
    #[error(
        "the predictor snapshot has format version {found}, but this build reads version {expected}"
    )]
    SnapshotVersion { found: u8, expected: u8 },
}
