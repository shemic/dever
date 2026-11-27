//! 活跃任务的幂等键由数据库唯一索引保护；已结束任务允许再次使用业务键。
#[cfg(all(test, feature = "process"))]
#[path = "../../../../test/rust/runtime/job/history.rs"]
mod history;

pub const TABLE: &str = "_dever_job";
pub const SQL: crate::database::Sql = crate::database::Sql {
    sqlite: SQLITE,
    postgres: POSTGRES,
};

const SQLITE: &str = concat!(
    "CREATE TABLE _dever_job (id TEXT PRIMARY KEY, target TEXT NOT NULL, ",
    "payload TEXT NOT NULL, schema TEXT NOT NULL, execution TEXT NOT NULL, execution_tenant INTEGER NOT NULL CHECK(execution_tenant >= 0), task_key TEXT NOT NULL, ",
    "state TEXT NOT NULL CHECK(state IN ('pending','running','completed','dead','blocked')), ",
    "attempt INTEGER NOT NULL DEFAULT 0 CHECK(attempt BETWEEN 0 AND 100), ",
    "retries INTEGER NOT NULL CHECK(retries BETWEEN 1 AND 100), ",
    "timeout_ms INTEGER NOT NULL CHECK(timeout_ms BETWEEN 1 AND 3600000), ",
    "available_at INTEGER NOT NULL, token TEXT, lease_until INTEGER, error TEXT, created_at INTEGER NOT NULL); ",
    "CREATE UNIQUE INDEX _dever_job_active_key ON _dever_job(execution_tenant,target,task_key) WHERE state IN ('pending','running'); ",
    // 终态仍保留审计记录，但不再占用领取与失租恢复的索引工作集。
    "CREATE INDEX _dever_job_ready ON _dever_job(state,available_at,id) WHERE state='pending' OR state='running'; ",
    "CREATE INDEX _dever_job_lease ON _dever_job(state,lease_until,id) WHERE state='running'; ",
);

const POSTGRES: &str = concat!(
    "CREATE TABLE _dever_job (id TEXT PRIMARY KEY, target TEXT NOT NULL, ",
    "payload TEXT NOT NULL, schema TEXT NOT NULL, execution TEXT NOT NULL, execution_tenant BIGINT NOT NULL CHECK(execution_tenant >= 0), task_key TEXT NOT NULL, ",
    "state TEXT NOT NULL CHECK(state IN ('pending','running','completed','dead','blocked')), ",
    "attempt BIGINT NOT NULL DEFAULT 0 CHECK(attempt BETWEEN 0 AND 100), ",
    "retries BIGINT NOT NULL CHECK(retries BETWEEN 1 AND 100), ",
    "timeout_ms BIGINT NOT NULL CHECK(timeout_ms BETWEEN 1 AND 3600000), ",
    "available_at BIGINT NOT NULL, token TEXT, lease_until BIGINT, error TEXT, created_at BIGINT NOT NULL); ",
    "CREATE UNIQUE INDEX _dever_job_active_key ON _dever_job(execution_tenant,target,task_key) WHERE state IN ('pending','running'); ",
    "CREATE INDEX _dever_job_ready ON _dever_job(available_at,id) WHERE state='pending' OR state='running'; ",
    "CREATE INDEX _dever_job_lease ON _dever_job(state,lease_until,id) WHERE state='running'; ",
);

/// 每张内部表独立追踪迁移历史，不能仅登记队列而漏掉调度表。
pub const SCHEDULE: crate::database::Sql = crate::database::Sql {
    sqlite: "CREATE TABLE _dever_job_schedule(target TEXT PRIMARY KEY,cron TEXT NOT NULL,cursor INTEGER NOT NULL)",
    postgres: "CREATE TABLE _dever_job_schedule(target TEXT PRIMARY KEY,cron TEXT NOT NULL,cursor BIGINT NOT NULL)",
};
pub const OCCURRENCE: crate::database::Sql = crate::database::Sql {
    sqlite: "CREATE TABLE _dever_job_occurrence(target TEXT NOT NULL,minute INTEGER NOT NULL,PRIMARY KEY(target,minute))",
    postgres: "CREATE TABLE _dever_job_occurrence(target TEXT NOT NULL,minute BIGINT NOT NULL,PRIMARY KEY(target,minute))",
};
pub const TABLES: [(&str, crate::database::Sql); 3] = [
    (TABLE, SQL),
    ("_dever_job_schedule", SCHEDULE),
    ("_dever_job_occurrence", OCCURRENCE),
];
