use std::path::PathBuf;

/// Everything that can go wrong in the engine.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("vector has {got} dimensions, the collection expects {expected}")]
    Dimension { expected: usize, got: usize },
    #[error("vector of point {id} contains a value that is not a finite number")]
    NonFinite { id: u64 },
    #[error("vector of point {id} is all zeros and cannot be used with cosine distance")]
    ZeroVector { id: u64 },
    #[error("invalid filter: {0}")]
    Filter(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("collection {0:?} does not exist")]
    NoSuchCollection(String),
    #[error("collection {0:?} already exists")]
    CollectionExists(String),
    #[error("the collection has no text field configured, so it has no keyword index")]
    NoTextIndex,
    #[error("records before sequence {first} are no longer in the write-ahead log")]
    Compacted { first: u64 },
    #[error("corrupt data in {}: {reason}", path.display())]
    Corrupt { path: PathBuf, reason: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
