//! Test 只同步驱动同一个消费步骤；领取、回滚、重试和确认不另写一套。
use super::*;

pub async fn drain<Handler, Work>(
    scope: &Scope,
    database: &Database,
    config: &Config,
    entries: &'static [Entry],
    schedules: &[Schedule],
    limit: i64,
    handler: Handler,
) -> Result<i64, Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    // Test 入口已检查 limit，并固定了独立池和租约策略；内部不再次验证。
    for schedule in schedules {
        let mut executor = database.acquire().await?;
        super::super::tick(&mut executor, scope, schedule, None, now()?).await?;
    }
    let handler = Arc::new(handler);
    let mut count = 0;
    let mut available = None;
    while count < limit {
        if available.is_none() {
            available = Some(database.acquire().await?);
        }
        let claim =
            queue::claim(available.as_mut().unwrap(), scope, now()?, config.lease_ms).await?;
        let Some(claim) = claim else { break };
        process(
            scope,
            database,
            None,
            config,
            entries,
            (claim, &mut available),
            &handler,
        )
        .await?;
        count += 1;
    }
    Ok(count)
}
