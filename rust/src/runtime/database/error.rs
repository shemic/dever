//! 驱动负责协议错误；分类用于语言错误分支，原始原因保留在 source 中。
use deadpool_sqlite::rusqlite;
use std::{error::Error as Cause, fmt, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pool,
    PoolExhausted,
    Connection,
    Timeout,
    Cancelled,
    Database,
    Constraint,
    NotFound,
    InvalidData,
    Migration,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
    cause: Option<Arc<dyn Cause + Send + Sync>>,
    pub related: Vec<Error>,
}

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            cause: None,
            related: Vec::new(),
        }
    }
    pub fn caused_by(mut self, cause: impl Cause + Send + Sync + 'static) -> Self {
        self.cause = Some(Arc::new(cause));
        self
    }
    #[cfg(all(feature = "postgres", feature = "job"))]
    pub(crate) fn postgres_disconnected(&self) -> bool {
        use deadpool_postgres::{PoolError, TimeoutType};
        self.cause.as_deref().is_some_and(|cause| match self.kind {
            Kind::Connection => {
                cause.is::<tokio_postgres::Error>()
                    || matches!(cause.downcast_ref::<PoolError>(), Some(PoolError::Backend(error))
                        if error.code().is_none_or(|code| matches!(code.code(), "57P01" | "57P02" | "57P03")))
            }
            // 主库切换期间新连接可能只完成 TCP 握手；建连到期走原有恢复路径。
            Kind::Timeout => matches!(
                cause.downcast_ref::<PoolError>(),
                Some(PoolError::Timeout(TimeoutType::Create))
            ),
            _ => false,
        })
    }
    pub fn with_cause(mut self, cause: Error) -> Self {
        self.related.push(cause);
        self
    }
}
impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 对外消息不携带 SQL 参数、地址或凭据，诊断仍可读取完整原因链。
        write!(out, "{:?}: {}", self.kind, self.message)
    }
}
impl Cause for Error {
    fn source(&self) -> Option<&(dyn Cause + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as _)
            .or_else(|| self.related.first().map(|cause| cause as _))
    }
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::{Error as Sqlite, ErrorCode};
        let kind = match &error {
            Sqlite::QueryReturnedNoRows => Kind::NotFound,
            Sqlite::InvalidColumnType(..)
            | Sqlite::FromSqlConversionFailure(..)
            | Sqlite::IntegralValueOutOfRange(..)
            | Sqlite::Utf8Error(..) => Kind::InvalidData,
            Sqlite::SqliteFailure(code, _) => match code.code {
                ErrorCode::ConstraintViolation => Kind::Constraint,
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => Kind::Timeout,
                ErrorCode::OperationInterrupted => Kind::Cancelled,
                ErrorCode::CannotOpen
                | ErrorCode::SystemIoFailure
                | ErrorCode::NotADatabase
                | ErrorCode::DatabaseCorrupt => Kind::Connection,
                _ => Kind::Database,
            },
            _ => Kind::Database,
        };
        let message = match &error {
            Sqlite::SqliteFailure(code, _) => format!("SQLite error {}", code.extended_code),
            _ => "SQLite operation failed".into(),
        };
        Self::new(kind, message).caused_by(error)
    }
}
impl From<crate::task::Error> for Error {
    fn from(error: crate::task::Error) -> Self {
        let kind = match error {
            crate::task::Error::Cancelled => Kind::Cancelled,
            crate::task::Error::Capacity => Kind::PoolExhausted,
            crate::task::Error::InvalidTimeout | crate::task::Error::InvalidGroupLimit => {
                Kind::InvalidData
            }
            crate::task::Error::GroupClosed => Kind::Cancelled,
        };
        Self::new(kind, format!("database worker failed: {error:?}"))
    }
}
#[cfg(feature = "postgres")]
impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        let kind = if error.is_closed() {
            Kind::Connection
        } else if let Some(code) = error.code() {
            match &code.code()[..2] {
                "23" => Kind::Constraint,
                "22" => Kind::InvalidData,
                _ if code.code() == "57014" => Kind::Cancelled,
                _ if code.code() == "55P03" => Kind::Timeout,
                "08" | "57" => Kind::Connection,
                _ => Kind::Database,
            }
        } else {
            Kind::Database
        };
        let message = error
            .code()
            .map(|code| format!("PostgreSQL error {}", code.code()))
            .unwrap_or_else(|| "PostgreSQL operation failed".into());
        Self::new(kind, message).caused_by(error)
    }
}
