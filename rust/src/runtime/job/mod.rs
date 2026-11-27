//! 持久队列复用数据库和任务作用域。业务 payload 与可信执行身份分别保存。

mod config;
#[cfg(feature = "postgres")]
mod heartbeat;
mod identity;
mod queue;
mod schedule;
pub mod schema;
mod status;
mod submission;
pub use schedule::{Schedule, tick};
pub use status::states;
mod worker;

use crate::database::{Error, Kind};
pub use config::{Config, Policy};
pub use queue::{Claim, block, claim, complete, fail};
pub use submission::{Item, Submission, enqueue, enqueue_many};
#[cfg(feature = "testing")]
pub use worker::drain;
pub use worker::{Entry, Failure, Workers, serve, start, start_tenants};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Execution {
    System {
        tenant: Option<i64>,
    },
    User {
        provider: String,
        subject: String,
        session: String,
        site: String,
        tenant: Option<String>,
        tenant_id: Option<i64>,
        permission: String,
    },
}

impl Execution {
    pub fn tenant(&self) -> Option<i64> {
        match self {
            Self::System { tenant } => *tenant,
            Self::User { tenant_id, .. } => *tenant_id,
        }
    }
}

fn identifier() -> Result<String, Error> {
    use std::fmt::Write;
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| Error::new(Kind::InvalidData, "Job identity randomness failed"))?;
    // 按原字节顺序一次写出 32 位十六进制，保留前导零和所有随机位。
    let mut value = String::with_capacity(32);
    write!(value, "{:032x}", u128::from_be_bytes(bytes)).unwrap();
    Ok(value)
}
