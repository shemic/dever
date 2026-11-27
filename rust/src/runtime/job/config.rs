//! 启动前固定 worker 和租约策略，SQLite 的租约必须覆盖完整执行超时。

use crate::database::{Error, Kind};

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub retries: i64,
    pub timeout_ms: i64,
}

impl Policy {
    pub fn valid(self) -> bool {
        (1..=100).contains(&self.retries) && (1..=3600000).contains(&self.timeout_ms)
    }

    pub fn valid_for(self, lease_ms: i64, sqlite: bool) -> bool {
        self.valid() && (!sqlite || self.timeout_ms < lease_ms)
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub workers: usize,
    pub shutdown_ms: i64,
    pub poll_ms: u64,
    pub lease_ms: i64,
    pub retry_base_ms: i64,
    pub retry_max_ms: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workers: 2,
            shutdown_ms: 30000,
            poll_ms: 250,
            lease_ms: 60000,
            retry_base_ms: 1000,
            retry_max_ms: 300000,
        }
    }
}

impl Config {
    pub fn validate(
        &self,
        mut policies: impl Iterator<Item = Policy>,
        connections: usize,
        sqlite: bool,
    ) -> Result<(), Error> {
        if !(1..=3600000).contains(&self.shutdown_ms)
            || !(1..=1024).contains(&self.workers)
            || self.poll_ms == 0
            || self.poll_ms > 300000
            || !(100..=7200000).contains(&self.lease_ms)
            || self.retry_base_ms <= 0
            || self.retry_max_ms < self.retry_base_ms
            || self.retry_max_ms > 7200000
            || connections <= self.workers
            || policies.any(|policy| !policy.valid_for(self.lease_ms, sqlite))
        {
            return Err(Error::new(
                Kind::InvalidData,
                "invalid Job policy, pool or lease configuration",
            ));
        }
        Ok(())
    }

    pub fn delay(&self, attempt: i64) -> i64 {
        // 领取次数由队列表约束及 claim 保证为 1..=100；标准库负责指数溢出饱和。
        self.retry_base_ms
            .saturating_mul(2i64.saturating_pow((attempt - 1) as u32))
            .min(self.retry_max_ms)
    }
}

impl crate::wire::setting::Decode for Config {
    fn decode<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        serde::Deserialize::deserialize(decoder)
    }
}
