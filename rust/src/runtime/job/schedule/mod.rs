//! 调度 cursor、窗口去重和入队共用一个事务；每轮最多推进 256 分钟。

#[cfg(feature = "postgres")]
use super::queue;
use super::{Policy, identifier};
mod parse;
use crate::{
    database::{Error, Executor, Kind},
    task::Scope,
};
use deadpool_sqlite::rusqlite::params;

#[derive(Clone)]
pub struct Schedule {
    pub target: &'static str,
    pub schema: &'static str,
    pub cron: &'static str,
    pub policy: Policy,
    compiled: std::sync::Arc<croner::Cron>,
}

pub async fn tick(
    executor: &mut Executor,
    scope: &Scope,
    entry: &Schedule,
    tenant: Option<i64>,
    now: i64,
) -> Result<usize, Error> {
    if tenant.is_some_and(|id| id <= 0) {
        return Err(Error::new(Kind::InvalidData, "invalid schedule tenant"));
    }
    let execution = crate::wire::json::Json::encode(&super::Execution::System { tenant })
        .map(crate::wire::json::Json::into_text)
        .map_err(|_| Error::new(Kind::InvalidData, "invalid schedule identity"))?;
    let tenant = tenant.unwrap_or(0);
    let entry = entry.clone();
    let current = now.div_euclid(60000);
    #[cfg(feature = "postgres")]
    if executor.is_postgres() {
        return queue::postgres_transaction(executor, scope, async move |client| {
            let insert = client.prepare_cached("INSERT INTO _dever_job_schedule(target,cron,cursor) VALUES ($1,$2,$3) ON CONFLICT(target) DO NOTHING").await?;
            client.execute(&insert, &[&entry.target,&entry.cron,&(current - 1)]).await?;
            let select = client.prepare_cached("SELECT cron,cursor FROM _dever_job_schedule WHERE target=$1 FOR UPDATE").await?;
            let row = client.query_one(&select, &[&entry.target]).await?;
            let saved: String = row.try_get(0)?;
            let cursor: i64 = row.try_get(1)?;
            if saved != entry.cron {
                return Err(Error::new(Kind::InvalidData, "persisted Job cron requires explicit migration"));
            }
            let end = current.min(cursor.saturating_add(256));
            if end <= cursor { return Ok(0); }
            let mut minutes = Vec::new();
            let mut ids = Vec::new();
            for minute in (cursor + 1)..=end {
                let millis = minute.checked_mul(60000).ok_or_else(|| Error::new(Kind::InvalidData,"schedule time overflow"))?;
                let date = chrono::DateTime::from_timestamp_millis(millis).ok_or_else(|| Error::new(Kind::InvalidData,"schedule time out of range"))?;
                if entry.compiled.is_time_matching(&date).map_err(|cause| Error::new(Kind::InvalidData,"invalid schedule date").caused_by(cause))? {
                    minutes.push(minute);
                    ids.push(identifier()?);
                }
            }
            let insert = client.prepare_cached(
                "WITH occurrences AS (
                    INSERT INTO _dever_job_occurrence(target,minute) SELECT $1,minute FROM unnest($2::bigint[]) AS planned(minute)
                    ON CONFLICT DO NOTHING RETURNING minute
                )
                INSERT INTO _dever_job(id,target,payload,schema,execution,task_key,state,retries,timeout_ms,available_at,created_at,execution_tenant)
                SELECT planned.id,$1,'null',$4,$8,planned.id,'pending',$5,$6,planned.minute*60000,$7,$9
                FROM unnest($2::bigint[],$3::text[]) AS planned(minute,id) JOIN occurrences USING(minute)"
            ).await?;
            let count = client.execute(&insert, &[&entry.target,&minutes,&ids,&entry.schema,&entry.policy.retries,&entry.policy.timeout_ms,&now,&execution,&tenant]).await?;
            let update = client.prepare_cached("UPDATE _dever_job_schedule SET cursor=$1 WHERE target=$2").await?;
            client.execute(&update, &[&end,&entry.target]).await?;
            Ok(count as usize)
        }).await;
    }
    executor.sqlite_transaction(scope, move |connection, _| {
        connection.prepare_cached("INSERT INTO _dever_job_schedule(target,cron,cursor) VALUES (?1,?2,?3) ON CONFLICT(target) DO NOTHING")?.execute(params![entry.target,entry.cron,current - 1])?;
        let (saved, cursor): (String,i64) = connection.prepare_cached("SELECT cron,cursor FROM _dever_job_schedule WHERE target=?1")?.query_row([entry.target], |row| Ok((row.get(0)?,row.get(1)?)))?;
        if saved != entry.cron {
            return Err(Error::new(Kind::InvalidData, "persisted Job cron requires explicit migration"));
        }
        let end = current.min(cursor.saturating_add(256));
        let mut count = 0;
        for minute in (cursor + 1)..=end {
            let millis = minute.checked_mul(60000).ok_or_else(|| Error::new(Kind::InvalidData,"schedule time overflow"))?;
            let date = chrono::DateTime::from_timestamp_millis(millis).ok_or_else(|| Error::new(Kind::InvalidData,"schedule time out of range"))?;
            if !entry.compiled.is_time_matching(&date).map_err(|cause| Error::new(Kind::InvalidData,"invalid schedule date").caused_by(cause))? {
                continue;
            }
            if connection.prepare_cached("INSERT INTO _dever_job_occurrence(target,minute) VALUES (?1,?2) ON CONFLICT DO NOTHING")?.execute(params![entry.target,minute])? == 0 {
                continue;
            }
            let id = identifier()?;
            connection.prepare_cached("INSERT INTO _dever_job(id,target,payload,schema,execution,task_key,state,retries,timeout_ms,available_at,created_at,execution_tenant) VALUES (?1,?2,'null',?3,?8,?1,'pending',?4,?5,?6,?7,?9)")?.execute(params![id,entry.target,entry.schema,entry.policy.retries,entry.policy.timeout_ms,millis,now,execution,tenant])?;
            count += 1;
        }
        if end > cursor {
            connection.prepare_cached("UPDATE _dever_job_schedule SET cursor=?1 WHERE target=?2")?.execute(params![end,entry.target])?;
        }
        Ok(count)
    }).await
}

impl Schedule {
    pub fn new(
        target: &'static str,
        schema: &'static str,
        cron: &'static str,
        policy: Policy,
    ) -> Result<Self, Error> {
        let compiled = parse::parse(cron).map_err(|cause| Error::new(Kind::InvalidData, cause))?;
        Ok(Self {
            target,
            schema,
            cron,
            policy,
            compiled: std::sync::Arc::new(compiled),
        })
    }
}
