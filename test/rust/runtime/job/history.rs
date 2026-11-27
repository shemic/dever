//! 在同一 SQLite 版本和真实历史快照上对照队列索引；原始负载数据只读。
use crate::{
    database::{Database, Error, Options},
    job, task,
};
use deadpool_sqlite::rusqlite::{Connection, OpenFlags};
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

const ORIGINAL: &str = "CREATE INDEX _dever_job_ready ON _dever_job(state,available_at,id); CREATE INDEX _dever_job_lease ON _dever_job(state,lease_until);";

#[test]
#[ignore = "requires DEVER_TEST_JOB_DATABASE and a new DEVER_TEST_JOB_OUTPUT"]
fn completed_history_index_cost() {
    let path = PathBuf::from(std::env::var_os("DEVER_TEST_JOB_DATABASE").unwrap());
    let output = std::env::var_os("DEVER_TEST_JOB_OUTPUT").unwrap();
    let source = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let version: String = source
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .unwrap();
    // 候选索引取自正式 DDL，不能在探针中另维护一份看起来相同的实现。
    let schema = Connection::open_in_memory().unwrap();
    schema.execute_batch(super::SQL.sqlite).unwrap();
    let current = schema.prepare("SELECT sql FROM sqlite_master WHERE name IN ('_dever_job_ready','_dever_job_lease') ORDER BY name").unwrap()
        .query_map([], |row| row.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap().join(";");
    let mut samples = serde_json::Map::new();
    for (name, indexes) in [("original", ORIGINAL), ("active", current.as_str())] {
        let snapshot = tempfile::NamedTempFile::new().unwrap();
        source
            .execute("VACUUM INTO ?1", [snapshot.path().to_str().unwrap()])
            .unwrap();
        let connection = Connection::open(snapshot.path()).unwrap();
        connection
            .execute_batch("DROP INDEX _dever_job_ready; DROP INDEX _dever_job_lease;")
            .unwrap();
        connection.execute_batch(indexes).unwrap();
        let queries = [
            "SELECT id FROM _dever_job WHERE state='running' AND lease_until <= ?1 ORDER BY lease_until,id LIMIT 256",
            "SELECT id,available_at FROM _dever_job WHERE state='pending' AND attempt < retries AND available_at <= ?1 UNION ALL SELECT id,available_at FROM _dever_job WHERE state='running' AND attempt < retries AND lease_until <= ?1 AND available_at <= ?1 ORDER BY available_at,id LIMIT 1",
        ];
        let plans = queries.map(|sql| {
            connection
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map([i64::MAX / 2], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        });
        if name == "active" {
            assert!(
                plans[0]
                    .iter()
                    .any(|plan| plan.contains("COVERING INDEX _dever_job_lease"))
            );
            assert!(plans[0].iter().all(|plan| !plan.contains("TEMP B-TREE")));
            assert!(
                plans[1]
                    .iter()
                    .any(|plan| plan.contains("INDEX _dever_job_ready"))
            );
        }
        let sizes: Vec<(String, i64)> = connection.prepare("SELECT name,sum(pgsize) FROM dbstat WHERE name IN ('_dever_job_ready','_dever_job_lease') GROUP BY name").unwrap()
            .query_map([], |row| Ok((row.get(0)?,row.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
        drop(connection);
        let seconds = task::run(false, 8, async |scope| {
            let database = Database::sqlite(
                snapshot.path(),
                false,
                Options {
                    max_page_size: 100,
                    max_connections: 2,
                    wait_timeout: Duration::from_secs(5),
                    io_timeout: Duration::from_secs(30),
                },
                None,
            )
            .await?;
            let mut executor = database.acquire().await?;
            let execution = job::Execution::System { tenant: None };
            for index in 0..2048 {
                job::enqueue(
                    &mut executor,
                    scope,
                    job::Submission {
                        target: "probe.save",
                        schema: "probe",
                        execution: &execution,
                        policy: job::Policy {
                            retries: 1,
                            timeout_ms: 1000,
                        },
                        items: job::Item {
                            key: format!("probe/{index}").as_str(),
                            payload: None,
                            at: 0,
                        },
                    },
                    0,
                )
                .await?;
            }
            let mut seconds = Vec::new();
            for repeat in 0..8 {
                let begin = Instant::now();
                for _ in 0..256 {
                    let now = job::worker::now()?;
                    let claim = job::claim(&mut executor, scope, now, 10000).await?.unwrap();
                    job::complete(&mut executor, scope, &claim, now, false).await?;
                }
                if repeat != 0 {
                    seconds.push(begin.elapsed().as_secs_f64());
                }
            }
            Ok::<_, Error>(seconds)
        })
        .unwrap()
        .unwrap();
        snapshot.close().unwrap();
        samples.insert(
            name.into(),
            serde_json::json!({"plans":plans,"index_bytes":sizes,"seconds":seconds}),
        );
    }
    let report = serde_json::json!({"sqlite_version":version,"source":path,"samples":samples,"source_read_only":true,"temporary_copies_removed":true,"contract":"Same real queue snapshot, application SQLite and job::claim/complete. Each variant seeds 2048 extra jobs through enqueue; one warmup and seven rounds of 256 claims/completions. No handler or independent Rust/Go comparison; index-cost diagnostic only."});
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .unwrap();
    serde_json::to_writer_pretty(&mut file, &report).unwrap();
    file.write_all(b"\n").unwrap();
    println!("{report}");
}
