//! 单条和批量入队使用相同的幂等写入。每批只占用一个事务。
use super::{Execution, Policy, identifier};
use crate::{
    database::{Error, Executor, Kind},
    task::Scope,
    value::Id,
    wire::json::Json,
};
use deadpool_sqlite::rusqlite::{Connection, Statement, params};

const INSERT: &str = "INSERT INTO _dever_job(id,target,payload,schema,execution,task_key,state,retries,timeout_ms,available_at,created_at,execution_tenant) VALUES (?1,?2,?3,?4,?5,?6,'pending',?7,?8,?9,?10,?11) ON CONFLICT(execution_tenant,target,task_key) WHERE state IN ('pending','running') DO NOTHING";
#[cfg(feature = "postgres")]
const POSTGRES_INSERT: &str = "INSERT INTO _dever_job AS queued(id,target,payload,schema,execution,task_key,state,retries,timeout_ms,available_at,created_at,execution_tenant) VALUES ($1,$2,$3,$4,$5,$6,'pending',$7,$8,$9,$10,$11) ON CONFLICT(execution_tenant,target,task_key) WHERE state IN ('pending','running') DO UPDATE SET id=queued.id RETURNING id";

pub struct Submission<'input, Items> {
    pub target: &'static str,
    pub schema: &'static str,
    pub execution: &'input Execution,
    pub policy: Policy,
    pub items: Items,
}

pub struct Item<Key> {
    pub key: Key,
    /// 无参数任务持久化为 JSON null。
    pub payload: Option<Json>,
    pub at: i64,
}

struct Queue {
    target: &'static str,
    schema: &'static str,
    execution: Json,
    tenant: i64,
    policy: Policy,
    now: i64,
}

impl Queue {
    fn prepare<Items>(submission: Submission<'_, Items>, now: i64) -> Result<(Self, Items), Error> {
        let Submission {
            target,
            schema,
            execution,
            policy,
            items,
        } = submission;
        if target.is_empty() || schema.is_empty() || !policy.valid() {
            return Err(Error::new(Kind::InvalidData, "invalid Job submission"));
        }
        let tenant = match execution.tenant() {
            Some(id) if id > 0 => id,
            None => 0,
            Some(_) => {
                return Err(Error::new(
                    Kind::InvalidData,
                    "invalid Job execution tenant",
                ));
            }
        };
        // 固定标量身份由 Serde 写出；每批只编码一次。
        let execution = Json::encode(execution)
            .map_err(|_| Error::new(Kind::InvalidData, "invalid Job execution identity"))?;
        Ok((
            Self {
                target,
                schema,
                execution,
                tenant,
                policy,
                now,
            },
            items,
        ))
    }

    fn sqlite(
        &self,
        connection: &Connection,
        insert: &mut Statement<'_>,
        key: &str,
        payload: Option<&Json>,
        at: i64,
        id: String,
    ) -> Result<Id, Error> {
        let inserted = insert.execute(params![
            id,
            self.target,
            payload.map_or("null", Json::as_str),
            self.schema,
            self.execution.as_str(),
            key,
            self.policy.retries,
            self.policy.timeout_ms,
            at,
            self.now,
            self.tenant
        ])?;
        // 新任务的 ID 已经持有；只有幂等冲突才读取既有任务。
        if inserted == 1 {
            return Ok(Id::from(id));
        }
        let id: String = connection.prepare_cached("SELECT id FROM _dever_job WHERE execution_tenant=?1 AND target=?2 AND task_key=?3 AND state IN ('pending','running')")?.query_row(params![self.tenant,self.target,key],|row|row.get(0))?;
        Ok(Id::from(id))
    }

    #[cfg(feature = "postgres")]
    async fn postgres(
        &self,
        client: &deadpool_postgres::Client,
        insert: &tokio_postgres::Statement,
        key: &str,
        payload: Option<&Json>,
        at: i64,
        id: String,
    ) -> Result<Id, Error> {
        let row = client
            .query_one(
                insert,
                &[
                    &id,
                    &self.target,
                    &payload.map_or("null", Json::as_str),
                    &self.schema,
                    &self.execution.as_str(),
                    &key,
                    &self.policy.retries,
                    &self.policy.timeout_ms,
                    &at,
                    &self.now,
                    &self.tenant,
                ],
            )
            .await?;
        Ok(Id::from(row.try_get::<_, String>(0)?))
    }
}

fn submission_id(key: &str) -> Result<String, Error> {
    if key.is_empty() || key.len() > 1024 {
        return Err(Error::new(Kind::InvalidData, "invalid Job submission"));
    }
    identifier()
}

pub async fn enqueue(
    executor: &mut Executor,
    scope: &Scope,
    submission: Submission<'_, Item<&str>>,
    now: i64,
) -> Result<Id, Error> {
    let (queue, Item { key, payload, at }) = Queue::prepare(submission, now)?;
    let id = submission_id(key)?;
    #[cfg(feature = "postgres")]
    if executor.is_postgres() {
        // 单条 SQL 沿用业务事务，没有事务时由 PostgreSQL 隐式提交。
        return executor
            .postgres_operation(async move |client| {
                let statement = client.prepare_cached(POSTGRES_INSERT).await?;
                queue
                    .postgres(client, &statement, key, payload.as_ref(), at, id)
                    .await
            })
            .await;
    }
    let key = key.to_owned();
    executor
        .sqlite_transaction(scope, move |connection, _| {
            let mut insert = connection.prepare_cached(INSERT)?;
            queue.sqlite(connection, &mut insert, &key, payload.as_ref(), at, id)
        })
        .await
}

pub async fn enqueue_many(
    executor: &mut Executor,
    scope: &Scope,
    submission: Submission<'_, Vec<Item<String>>>,
    now: i64,
) -> Result<Vec<Id>, Error> {
    let (queue, items) = Queue::prepare(submission, now)?;
    #[cfg(feature = "postgres")]
    if executor.is_postgres() {
        return super::queue::postgres_transaction(executor, scope, async move |client| {
            let insert = client.prepare_cached(POSTGRES_INSERT).await?;
            let mut ids = Vec::with_capacity(items.len());
            for Item { key, payload, at } in items {
                let id = submission_id(&key)?;
                ids.push(
                    queue
                        .postgres(client, &insert, &key, payload.as_ref(), at, id)
                        .await?,
                );
            }
            Ok(ids)
        })
        .await;
    }
    executor
        .sqlite_transaction(scope, move |connection, check| {
            let mut insert = connection.prepare_cached(INSERT)?;
            let mut ids = Vec::with_capacity(items.len());
            for Item { key, payload, at } in items {
                check()?;
                let id = submission_id(&key)?;
                ids.push(queue.sqlite(connection, &mut insert, &key, payload.as_ref(), at, id)?);
            }
            Ok(ids)
        })
        .await
}
