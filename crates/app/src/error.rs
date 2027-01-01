//! The one error type subjects return. Transports decide how it reads on
//! the wire (`server::procedures::ProcedureError`, HTTP status codes).

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found: {0}")]
    NotFound(String),
    /// The caller's input is wrong; saying so again will not help.
    #[error("{0}")]
    Invalid(String),
    /// The input is fine but the current state refuses it.
    #[error("{0}")]
    Conflict(String),
    /// Something outside foer (SMTP, object storage, Zernio, Attio) failed.
    #[error("{0}")]
    Upstream(String),
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn not_found(what: impl Into<String>) -> Self {
        Error::NotFound(what.into())
    }
    pub fn invalid(what: impl Into<String>) -> Self {
        Error::Invalid(what.into())
    }
    pub fn conflict(what: impl Into<String>) -> Self {
        Error::Conflict(what.into())
    }
    pub fn upstream(what: impl std::fmt::Display) -> Self {
        Error::Upstream(what.to_string())
    }
}
