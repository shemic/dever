//! 固定数量的 Scope 任务消费一个物理队列；普通 Job 的业务写入与确认共用事务。
mod tenants;
#[cfg(feature = "testing")]
mod testing;
use super::{Claim, Config, Policy, Schedule, queue};
use crate::{
    database::{Database, Error, Executor, Kind},
    task::{Scope, Task, Timed},
};
use futures_util::{FutureExt, StreamExt, stream::FuturesUnordered};
use std::{future::Future, panic::AssertUnwindSafe, sync::Arc, time::Duration};
pub use tenants::start_tenants;
use tenants::{Cursor, Queues};
#[cfg(feature = "testing")]
pub use testing::drain;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
pub struct Entry {
    pub target: &'static str,
    pub schema: &'static str,
    pub policy: Policy,
    pub long: bool,
}

#[derive(Debug)]
pub enum Failure {
    Blocked(String),
    Handler(String),
    LeaseLost(String),
}
impl Failure {
    pub fn blocked(cause: impl std::fmt::Display) -> Self {
        Self::Blocked(cause.to_string())
    }
    pub fn handler(cause: impl std::fmt::Display) -> Self {
        Self::Handler(cause.to_string())
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, cause) = match self {
            Self::Blocked(cause) => ("blocked", cause),
            Self::Handler(cause) => ("handler", cause),
            Self::LeaseLost(cause) => ("lease lost", cause),
        };
        write!(out, "Job {kind}: {cause}")
    }
}

pub struct Workers {
    stop: CancellationToken,
    task: Task<Result<(), Error>>,
}
impl Workers {
    /// 直接等待 Tokio 信号或 worker 故障；收到退出信号后按既有 stop 合同排空。
    pub async fn serve(mut self, shutdown_ms: i64) -> Result<(), Error> {
        tokio::select! {
            result=&mut self.task => result?,
            result=crate::task::shutdown() => { result.map_err(|e|Error::new(Kind::Connection,e.to_string()))?; self.stop(shutdown_ms).await }
        }
    }

    /// 停止领取新任务；期限到达后取消并等待业务与阻塞子任务真正退出。
    pub async fn stop(self, timeout_ms: i64) -> Result<(), Error> {
        self.stop.cancel();
        match self.task.timeout(timeout_ms).await? {
            Timed::Ready(result) => result,
            Timed::Expired(Some(Err(error))) => Err(error),
            Timed::Expired(_) => Err(Error::new(Kind::Timeout, "Job shutdown deadline expired")),
        }
    }
}

struct State {
    queues: Queues,
    config: Config,
    entries: &'static [Entry],
    schedules: Vec<Schedule>,
}

pub fn start<Handler, Work>(
    scope: &Scope,
    database: Database,
    tenant: Option<i64>,
    config: Config,
    entries: &'static [Entry],
    schedules: Vec<Schedule>,
    handler: Handler,
) -> Result<Workers, Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    config.validate(
        entries.iter().map(|entry| entry.policy),
        database.connections(),
        !database.is_postgres(),
    )?;
    if tenant.is_some_and(|id| id <= 0) {
        return Err(Error::new(Kind::InvalidData, "invalid Job queue tenant"));
    }
    validate_schedules(entries, &schedules)?;
    launch(
        scope,
        State {
            queues: Queues::Single { database, tenant },
            config,
            entries,
            schedules,
        },
        handler,
    )
}
fn validate_schedules(entries: &[Entry], schedules: &[Schedule]) -> Result<(), Error> {
    for schedule in schedules {
        if !entries.iter().any(|entry| {
            entry.target == schedule.target
                && entry.schema == schedule.schema
                && entry.policy.retries == schedule.policy.retries
                && entry.policy.timeout_ms == schedule.policy.timeout_ms
        }) {
            return Err(Error::new(
                Kind::InvalidData,
                "schedule does not match a declared Job",
            ));
        }
    }
    Ok(())
}

fn launch<Handler, Work>(scope: &Scope, state: State, handler: Handler) -> Result<Workers, Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    let state = Arc::new(state);
    // worker 共享已绑定的处理器；每个 Job 不再复制处理器捕获的配置和数据库上下文。
    let handler = Arc::new(handler);
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    let task = scope.spawn(move |scope| async move {
        let mut workers = FuturesUnordered::new();
        for index in 0..state.config.workers {
            let (state, stop, handler) = (state.clone(), stopped.clone(), handler.clone());
            workers.push(scope.spawn(move |scope| run(scope, state, stop, handler, index == 0))?);
        }
        while let Some(result) = workers.next().await {
            result??;
        }
        Ok(())
    })?;
    Ok(Workers { stop, task })
}

async fn run<Handler, Work>(
    scope: Scope,
    state: Arc<State>,
    stop: CancellationToken,
    handler: Arc<Handler>,
    scheduler: bool,
) -> Result<(), Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    let State {
        queues,
        config,
        entries,
        schedules,
    } = &*state;
    let mut cursor = Cursor::default();
    let mut available: Option<Executor> = None;
    while !stop.is_cancelled() {
        let step: Result<bool, Error> = async {
            if let Some(tenants::Selected { database, tenant }) =
                queues.next(&scope, &mut cursor, &mut available).await?
            {
                // 同库连续任务复用已完成事务的连接；切租户前由队列选择归还。
                if available.is_none() {
                    available = Some(database.acquire().await?);
                }
                let executor = available.as_mut().unwrap();
                if scheduler {
                    for schedule in schedules {
                        super::tick(executor, &scope, schedule, tenant, now()?).await?;
                    }
                }
                if let Some(claim) = queue::claim(executor, &scope, now()?, config.lease_ms).await?
                {
                    process(
                        &scope,
                        &database,
                        tenant,
                        config,
                        entries,
                        (claim, &mut available),
                        &handler,
                    )
                    .await?;
                    return Ok(true);
                }
            }
            Ok(false)
        }
        .await;
        let delay = match step {
            Ok(claimed) => {
                if !claimed {
                    drop(available.take());
                }
                if !cursor.should_pause(claimed) {
                    continue;
                }
                config.poll_ms
            }
            #[cfg(feature = "postgres")]
            Err(error) if error.postgres_disconnected() => {
                eprintln!("Job queue disconnected: {error}");
                drop(available.take());
                // 恢复后重新从队列领取；旧连接上的事务不能直接重放。
                config.poll_ms.max(1000)
            }
            Err(error) => return Err(error),
        };
        tokio::select! { ()=stop.cancelled()=>{},()=tokio::time::sleep(Duration::from_millis(delay))=>{} }
    }
    Ok(())
}

async fn process<Handler, Work>(
    scope: &Scope,
    database: &Database,
    tenant: Option<i64>,
    config: &Config,
    entries: &[Entry],
    (claim, available): (Arc<Claim>, &mut Option<Executor>),
    handler: &Arc<Handler>,
) -> Result<(), Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    // 已完成事务直接留在 worker 的槽位中，不通过 process 的异步结果搬运。
    let mut executor = available.take().unwrap();
    let entry = entries
        .iter()
        .find(|entry| entry.target == claim.target && entry.schema == claim.schema);
    let outcome = match entry {
        Some(entry)
            if claim.execution_tenant == tenant.unwrap_or(0)
                && entry.policy.retries == claim.policy.retries
                && entry.policy.timeout_ms == claim.policy.timeout_ms =>
        {
            let (value, handler, task_database) =
                (claim.clone(), handler.clone(), database.clone());
            let long = entry.long;
            let work = move |scope: Scope| async move {
                // 领取已结束短事务；直接移交同一租约，避免归还后再次借出并校验连接。
                let owner = if long {
                    false
                } else {
                    executor.begin(&scope).await.map_err(Failure::handler)?
                };
                let executor = handler(value, executor, scope).await?;
                if !executor.belongs_to(&task_database) {
                    return Err(Failure::blocked("handler returned a different database"));
                }
                Ok((executor, owner))
            };
            // 等待已包含 Scope 的后代汇合；只在这一 Job 边界隔离故障，保留源码位置。
            let result = AssertUnwindSafe(wait(scope, database, config, &claim, work))
                .catch_unwind()
                .await
                .unwrap_or_else(|fault| Err(Failure::handler(crate::wire::task_fault(&fault))));
            match result {
                Ok((mut executor, owner)) => {
                    // 同一个事务中检查租约后确认，失租或确认失败使业务写入回滚。
                    queue::complete(&mut executor, scope, &claim, now()?, owner)
                        .await
                        .map(|()| executor)
                        .map_err(|error| Failure::LeaseLost(error.to_string()))
                }
                Err(error) => Err(error),
            }
        }
        _ => {
            drop(executor);
            Err(Failure::blocked(
                "queued Job no longer matches its declaration or tenant",
            ))
        }
    };
    match outcome {
        Ok(executor) => {
            *available = Some(executor);
            Ok(())
        }
        Err(error) => {
            eprintln!("{error}");
            if matches!(error, Failure::LeaseLost(_)) {
                return Ok(());
            }
            let mut executor = database.acquire().await?;
            match error {
                Failure::Blocked(cause) => {
                    queue::block(&mut executor, scope, &claim, now()?, &cause).await?
                }
                Failure::Handler(cause) => {
                    queue::fail(&mut executor, scope, &claim, now()?, config, &cause).await?
                }
                Failure::LeaseLost(_) => unreachable!(),
            }
            *available = Some(executor);
            Ok(())
        }
    }
}

async fn wait<Work>(
    scope: &Scope,
    database: &Database,
    config: &Config,
    claim: &Claim,
    work: impl FnOnce(Scope) -> Work + Send + 'static,
) -> Result<(Executor, bool), Failure>
where
    Work: Future<Output = Result<(Executor, bool), Failure>> + Send + 'static,
{
    #[cfg(feature = "postgres")]
    if database.is_postgres() {
        let task = scope
            .spawn(work)
            .map_err(|cause| Failure::handler(format!("{cause:?}")))?;
        return super::heartbeat::run(database, config, claim, task).await;
    }
    #[cfg(not(feature = "postgres"))]
    let _ = (scope, database, config);
    // SQLite 无续租并行任务；直接等待处理器，超时先取消并排空本边界再重试。
    let deadline =
        tokio::time::Instant::now() + Duration::from_millis(claim.policy.timeout_ms as u64);
    let result = scope
        .within(async |boundary| {
            // 原地固定处理器 future，超时组合只持有借用，避免搬运整个执行状态。
            let work = std::pin::pin!(work(boundary.shared()));
            tokio::time::timeout_at(deadline, work)
                .await
                .map_err(|_| Failure::handler("handler deadline expired"))?
        })
        .await;
    // 处理器返回不代表后代已退出；排空期间到期也不能提交业务事务。
    if result.is_ok() && tokio::time::Instant::now() >= deadline {
        Err(Failure::handler("handler deadline expired"))
    } else {
        result
    }
}
pub(super) fn now() -> Result<i64, Error> {
    use crate::value::calendar::DateTime;
    DateTime::now()
        .map(DateTime::millis)
        .map_err(|cause| Error::new(Kind::InvalidData, cause))
}

/// 多库 worker 共用入口收尾；任一故障退出后，其余任务由同一 Scope 取消并等待。
pub async fn serve(workers: Vec<Workers>, shutdown_ms: i64) -> Result<(), Error> {
    let mut running = workers
        .into_iter()
        .map(|worker| worker.serve(shutdown_ms))
        .collect::<FuturesUnordered<_>>();
    while let Some(result) = running.next().await {
        result?;
    }
    Ok(())
}
