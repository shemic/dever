//! claim 与租约变更使用短事务；只有当前有效 token 可以确认或失败一项执行。

use super::{Config, Policy, identifier};
use crate::{
    database::{Error, Executor, Kind},
    task::Scope,
};
use deadpool_sqlite::rusqlite::{OptionalExtension, params};
use std::{sync::Arc, time::Instant};

// 调用者提供的时间是本次操作的起点；数据库排队和写锁等待不能冻结租约时钟。
fn elapsed(now: i64, started: Instant) -> Result<i64, Error> {
    i64::try_from(started.elapsed().as_millis())
        .ok()
        .and_then(|millis| now.checked_add(millis))
        .ok_or_else(|| Error::new(Kind::InvalidData, "Job timestamp overflow"))
}

#[derive(Debug)]
pub struct Claim {
    pub id: String,
    pub target: String,
    pub payload: String,
    pub schema: String,
    pub execution: String,
    pub execution_tenant: i64,
    pub policy: Policy,
    pub attempt: i64,
    pub token: String,
    pub lease_until: i64,
}

#[cfg(feature = "postgres")]
pub(super) async fn postgres_transaction<Value>(
    executor: &mut Executor,
    scope: &Scope,
    operation: impl AsyncFnOnce(&mut deadpool_postgres::Client) -> Result<Value, Error>,
) -> Result<Value, Error> {
    let owner = executor.begin(scope).await?;
    let outcome = executor.postgres_operation(operation).await;
    let finish = executor.finish(scope, owner, outcome.is_ok()).await;
    match (outcome, finish) {
        (Err(error), Err(cause)) => Err(error.with_cause(cause)),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
    }
}

pub async fn claim(
    executor: &mut Executor,
    scope: &Scope,
    now: i64,
    lease_ms: i64,
) -> Result<Option<Arc<Claim>>, Error> {
    let started = Instant::now();
    let token = identifier()?;
    #[cfg(feature = "postgres")]
    if executor.is_postgres() {
        return executor.postgres_operation(async move |client| {
            if lease_ms <= 0 || now.checked_add(lease_ms).is_none() {
                return Err(Error::new(Kind::InvalidData, "invalid Job lease"));
            }
            let statement = client.prepare_cached(
                "WITH clock AS MATERIALIZED (
                    SELECT $1::bigint + GREATEST(0, FLOOR(EXTRACT(EPOCH FROM (clock_timestamp() - statement_timestamp())) * 1000))::bigint AS current
                ), candidate AS MATERIALIZED (
                    SELECT id FROM _dever_job WHERE available_at <= (SELECT current FROM clock)
                    AND attempt < retries AND (state='pending' OR (state='running' AND lease_until <= (SELECT current FROM clock)))
                    ORDER BY available_at,id LIMIT 1 FOR UPDATE SKIP LOCKED
                ), expired AS MATERIALIZED (
                    SELECT id FROM _dever_job WHERE state='running' AND lease_until <= (SELECT current FROM clock)
                    AND id NOT IN (SELECT id FROM candidate)
                    ORDER BY lease_until,id LIMIT 256 FOR UPDATE SKIP LOCKED
                ), recovered AS (
                    UPDATE _dever_job SET state=CASE WHEN attempt >= retries THEN 'dead' ELSE 'pending' END,
                    token=NULL,lease_until=NULL,error='lease expired'
                    WHERE id IN (SELECT id FROM expired)
                )
                UPDATE _dever_job AS queued SET state='running',attempt=queued.attempt+1,token=$2,
                    lease_until=(SELECT current FROM clock)+$3::bigint,
                    error=CASE WHEN queued.state='running' THEN 'lease expired' ELSE queued.error END
                FROM candidate WHERE queued.id=candidate.id
                RETURNING queued.id,queued.target,substr(queued.payload,1,16777217),queued.schema,
                    substr(queued.execution,1,16777217),queued.retries,queued.timeout_ms,queued.attempt,queued.lease_until,queued.execution_tenant"
            ).await?;
            let current = elapsed(now, started)?;
            let row = client.query_opt(&statement, &[&current,&token,&lease_ms]).await?;
            row.map(|row| Ok(Arc::new(Claim {
                id: row.try_get(0)?, target: row.try_get(1)?, payload: row.try_get(2)?,
                schema: row.try_get(3)?, execution: row.try_get(4)?,
                policy: Policy { retries: row.try_get(5)?, timeout_ms: row.try_get(6)? },
                attempt: row.try_get(7)?, token, lease_until: row.try_get(8)?, execution_tenant: row.try_get(9)?,
            }))).transpose()
        }).await;
    }
    executor.sqlite_transaction(scope, move |connection, _| {
        let now = elapsed(now, started)?;
        let lease_until = now.checked_add(lease_ms).filter(|_| lease_ms > 0)
            .ok_or_else(|| Error::new(Kind::InvalidData, "invalid Job lease"))?;
        connection.prepare_cached("UPDATE _dever_job SET state=CASE WHEN attempt >= retries THEN 'dead' ELSE 'pending' END, token=NULL,lease_until=NULL,error='lease expired' WHERE id IN (SELECT id FROM _dever_job WHERE state='running' AND lease_until <= ?1 ORDER BY lease_until,id LIMIT 256)")?.execute([now])?;
        // 复合查询直接按索引归并两种状态，SQLite 取首项后停止，不另建临时排序表。
        let value = connection.prepare_cached(
            "SELECT id,target,substr(payload,1,16777217),schema,substr(execution,1,16777217),retries,timeout_ms,attempt,execution_tenant FROM _dever_job
            WHERE id=(SELECT id FROM (
                SELECT id,available_at FROM _dever_job WHERE state='pending' AND attempt < retries AND available_at <= ?1
                UNION ALL
                SELECT id,available_at FROM _dever_job WHERE state='running' AND attempt < retries AND lease_until <= ?1 AND available_at <= ?1
                ORDER BY available_at,id LIMIT 1
            ))"
        )?.query_row([now],|row| Ok(Arc::new(Claim { id:row.get(0)?,target:row.get(1)?,payload:row.get(2)?,schema:row.get(3)?,execution:row.get(4)?,policy:Policy { retries:row.get(5)?,timeout_ms:row.get(6)? },attempt:row.get::<_,i64>(7)?+1,token,lease_until,execution_tenant:row.get(8)? }))).optional()?;
        if let Some(value) = &value {
            // token 已移入领取结果，写入时直接借用同一份字符串。
            connection.prepare_cached("UPDATE _dever_job SET state='running',attempt=?1,token=?2,lease_until=?3,error=CASE WHEN state='running' THEN 'lease expired' ELSE error END WHERE id=?4")?.execute(params![value.attempt,value.token,lease_until,value.id])?;
        }
        Ok(value)
    }).await
}

#[cfg(feature = "postgres")]
pub(super) async fn renew(
    executor: &mut Executor,
    claim: &Claim,
    now: i64,
    lease_ms: i64,
) -> Result<i64, Error> {
    let started = Instant::now();
    if lease_ms <= 0 || now.checked_add(lease_ms).is_none() {
        return Err(Error::new(Kind::InvalidData, "invalid Job lease"));
    }
    executor.postgres_operation(async |client| {
        let statement = client.prepare_cached(
            "WITH locked AS MATERIALIZED (
                SELECT id FROM _dever_job WHERE id=$1 FOR UPDATE
            ), clock AS MATERIALIZED (
                SELECT id,$3::bigint + GREATEST(0, FLOOR(EXTRACT(EPOCH FROM (clock_timestamp() - statement_timestamp())) * 1000))::bigint AS current FROM locked
            )
            UPDATE _dever_job AS queued SET lease_until=GREATEST(queued.lease_until,clock.current+$4::bigint)
            FROM clock WHERE queued.id=clock.id AND queued.state='running' AND queued.token=$2 AND queued.lease_until > clock.current
            RETURNING queued.lease_until"
        ).await?;
        let current = elapsed(now, started)?;
        client.query_opt(&statement, &[&claim.id,&claim.token,&current,&lease_ms]).await?
            .ok_or_else(|| Error::new(Kind::InvalidData, "Job lease ownership lost"))?
            .try_get(0).map_err(Error::from)
    }).await
}

pub async fn complete(
    executor: &mut Executor,
    scope: &Scope,
    claim: &Arc<Claim>,
    now: i64,
    owner: bool,
) -> Result<(), Error> {
    #[cfg(feature = "stored-bytes")]
    let direct = executor.files.is_empty();
    #[cfg(not(feature = "stored-bytes"))]
    let direct = true;
    if owner && !executor.is_postgres() && direct {
        let started = Instant::now();
        let claim = claim.clone();
        return executor
            .sqlite_finish(scope, move |connection| {
                sqlite_transition(connection, &claim, now, started, "completed", now, None)
            })
            .await;
    }
    let outcome = transition(executor, scope, claim, now, "completed", now, None).await;
    if !owner {
        return outcome;
    }
    let finish = executor.finish(scope, owner, outcome.is_ok()).await;
    match (outcome, finish) {
        (Err(error), Err(cause)) => Err(error.with_cause(cause)),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

pub async fn block(
    executor: &mut Executor,
    scope: &Scope,
    claim: &Arc<Claim>,
    now: i64,
    cause: &str,
) -> Result<(), Error> {
    transition(executor, scope, claim, now, "blocked", now, Some(cause)).await
}

pub async fn fail(
    executor: &mut Executor,
    scope: &Scope,
    claim: &Arc<Claim>,
    now: i64,
    config: &Config,
    cause: &str,
) -> Result<(), Error> {
    let state = if claim.attempt >= claim.policy.retries {
        "dead"
    } else {
        "pending"
    };
    let at = now
        .checked_add(config.delay(claim.attempt))
        .ok_or_else(|| Error::new(Kind::InvalidData, "Job retry timestamp overflow"))?;
    transition(executor, scope, claim, now, state, at, Some(cause)).await
}

async fn transition(
    executor: &mut Executor,
    scope: &Scope,
    claim: &Arc<Claim>,
    now: i64,
    state: &'static str,
    at: i64,
    error: Option<&str>,
) -> Result<(), Error> {
    let started = Instant::now();
    #[cfg(feature = "postgres")]
    if executor.is_postgres() {
        return executor.postgres_operation(async move |client| {
            let statement = client.prepare_cached(
                "WITH locked AS MATERIALIZED (
                    SELECT id FROM _dever_job WHERE id=$4 FOR UPDATE
                ), clock AS MATERIALIZED (
                    SELECT id,$6::bigint + GREATEST(0, FLOOR(EXTRACT(EPOCH FROM (clock_timestamp() - statement_timestamp())) * 1000))::bigint AS current FROM locked
                )
                UPDATE _dever_job AS queued SET state=$1,available_at=clock.current+$2::bigint,error=$3,token=NULL,lease_until=NULL
                FROM clock WHERE queued.id=clock.id AND queued.state='running' AND queued.token=$5 AND queued.lease_until > clock.current"
            ).await?;
            let current = elapsed(now, started)?;
            let delay = at.checked_sub(now).ok_or_else(|| Error::new(Kind::InvalidData, "Job retry timestamp overflow"))?;
            let changed = client.execute(&statement, &[&state,&delay,&error,&claim.id,&claim.token,&current]).await?;
            if changed == 1 { Ok(()) } else {
                Err(Error::new(Kind::InvalidData, "Job lease ownership lost"))
            }
        }).await;
    }
    // 先取得写锁再检查租约；已有业务事务仍复用，确认失败会标记整个事务回滚。
    // 领取、处理和确认共用同一份任务；跨阻塞边界不再复制 id 与 token。
    let claim = claim.clone();
    let error = error.map(str::to_owned);
    executor
        .sqlite_transaction(scope, move |connection, _| {
            sqlite_transition(
                connection,
                &claim,
                now,
                started,
                state,
                at,
                error.as_deref(),
            )
        })
        .await
}

fn sqlite_transition(
    connection: &deadpool_sqlite::rusqlite::Connection,
    claim: &Claim,
    now: i64,
    started: Instant,
    state: &'static str,
    at: i64,
    error: Option<&str>,
) -> Result<(), Error> {
    let current = elapsed(now, started)?;
    let at = current
        .checked_add(at - now)
        .ok_or_else(|| Error::new(Kind::InvalidData, "Job retry timestamp overflow"))?;
    let changed = connection.prepare_cached("UPDATE _dever_job SET state=?1,available_at=?2,error=?3,token=NULL,lease_until=NULL WHERE id=?4 AND state='running' AND token=?5 AND lease_until > ?6")?.execute(params![state,at,error,claim.id,claim.token,current])?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::new(Kind::InvalidData, "Job lease ownership lost"))
    }
}
