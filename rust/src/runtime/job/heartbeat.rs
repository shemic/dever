//! PostgreSQL 心跳使用独立租约；失租先取消并汇合业务，不能把迟到成功当作续租成功。
use super::{Claim, Config, Failure, queue, worker::now};
use crate::{
    database::{Database, Executor},
    task::Task,
};
use std::time::Duration;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};

pub(super) async fn run(
    database: &Database,
    config: &Config,
    claim: &Claim,
    mut task: Task<Result<(Executor, bool), Failure>>,
) -> Result<(Executor, bool), Failure> {
    let deadline = Instant::now() + Duration::from_millis(claim.policy.timeout_ms as u64);
    let mut failure = tokio::select! {
        biased;
        result=&mut task=>{
            let result=result.map_err(|cause|Failure::handler(format!("{cause:?}")))?;
            // 处理器可能占满一次 poll；成功与计时器同时就绪也不能越过截止时间。
            return if result.is_ok() && Instant::now()>=deadline {
                Err(Failure::handler("handler deadline expired"))
            } else {result};
        },
        ()=sleep_until(deadline)=>Failure::handler("handler deadline expired"),
        cause=maintain(database,config,claim)=>Failure::LeaseLost(cause),
    };
    let cleanup = match task.stop().await {
        Ok(Some(Err(cause))) => Some(cause.to_string()),
        Err(cause) => Some(format!("{cause:?}")),
        // 已完成的连接直接析构回滚。失租后不能再提交业务。
        Ok(_) => None,
    };
    if let Some(cause) = cleanup {
        let (Failure::Blocked(message) | Failure::Handler(message) | Failure::LeaseLost(message)) =
            &mut failure;
        message.push_str("; handler cleanup: ");
        message.push_str(&cause);
    }
    Err(failure)
}
async fn maintain(database: &Database, config: &Config, claim: &Claim) -> String {
    let mut until = claim.lease_until;
    loop {
        let current = match now() {
            Ok(now) => now,
            Err(error) => return error.to_string(),
        };
        let remaining = until.saturating_sub(current);
        if remaining <= 0 {
            return "lease deadline expired".into();
        }
        let deadline = Instant::now() + Duration::from_millis(remaining as u64);
        sleep(Duration::from_millis(
            (remaining.min(config.lease_ms) / 3).max(1) as u64,
        ))
        .await;
        let renewal = async {
            let mut executor = database.acquire().await?;
            queue::renew(&mut executor, claim, now()?, config.lease_ms).await
        };
        match timeout_at(deadline, renewal).await {
            Ok(Ok(value)) => until = value,
            Ok(Err(error)) => return error.to_string(),
            Err(_) => return "lease renewal deadline expired".into(),
        }
    }
}
