use super::*;
use dever_runtime::job::{Entry, Failure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
static ENTRIES: [Entry; 1] = [Entry {
    target: "content.article.publish",
    schema: "v1",
    policy: POLICY,
    long: false,
}];

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_worker_rejects_success_returned_after_the_handler_deadline() {
    static ENTRY: [Entry; 1] = [Entry {
        target: "content.article.publish",
        schema: "v1",
        policy: Policy {
            retries: 1,
            timeout_ms: 100,
        },
        long: false,
    }];
    let url = std::env::var("DEVER_TEST_POSTGRES").expect("isolated PostgreSQL test connection");
    task::run(true, 32, async |scope| {
        let mut settings = options();
        settings.max_connections = 4;
        settings.wait_timeout = Duration::from_secs(2);
        let database = Database::postgres(url.parse().unwrap(), None, settings).await?;
        let mut executor = database.acquire().await?;
        executor
            .migrate_group(
                scope,
                job::schema::TABLES
                    .into_iter()
                    .map(|(name, sql)| (name, sql, None))
                    .collect(),
            )
            .await?;
        executor
            .execute(
                scope,
                Sql::same("CREATE TABLE effects(value BIGINT)"),
                vec![],
            )
            .await?;
        let mut input = submission("late-success", 0);
        input.policy = ENTRY[0].policy;
        job::enqueue(&mut executor, scope, input, 0).await?;
        drop(executor);
        let worker = job::start(
            scope,
            database.clone(),
            None,
            config(),
            &ENTRY,
            vec![],
            |_, mut executor, scope| async move {
                executor
                    .execute(&scope, Sql::same("INSERT INTO effects VALUES (1)"), vec![])
                    .await
                    .map_err(Failure::handler)?;
                // 模拟一次不让出调度的业务计算：返回时结果和截止计时器同时就绪。
                std::thread::sleep(Duration::from_millis(200));
                Ok(executor)
            },
        )?;
        let final_state = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let rows = state(&database, scope).await;
                if rows
                    .iter()
                    .any(|(state, _)| state == "completed" || state == "dead")
                {
                    break rows;
                }
                task::sleep(2).await.unwrap();
            }
        })
        .await
        .unwrap();
        worker.stop(1000).await?;
        assert_eq!(final_state, [("dead".into(), 1)]);
        let mut executor = database.acquire().await?;
        assert_eq!(
            executor
                .query_one(
                    scope,
                    Sql::same("SELECT COUNT(*) FROM effects"),
                    vec![],
                    |row| row.get::<i64>(0)
                )
                .await?,
            Some(0)
        );
        let cause = executor
            .query_one(
                scope,
                Sql::same("SELECT error FROM _dever_job"),
                vec![],
                |row| row.get::<String>(0),
            )
            .await?
            .unwrap();
        assert!(cause.contains("handler deadline expired"), "{cause}");
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_worker_resumes_after_disconnect_while_claiming() {
    let url = std::env::var("DEVER_TEST_POSTGRES").expect("isolated PostgreSQL test connection");
    task::run(true, 32, async |scope| {
        let mut options = options();
        options.max_connections = 4;
        let admin = Database::postgres(url.parse().unwrap(), None, options).await?;
        let database = Database::postgres(
            format!("{url} application_name=dever_worker_disconnect")
                .parse()
                .unwrap(),
            None,
            options,
        )
        .await?;
        let mut gate = admin.acquire().await?;
        gate.migrate_group(
            scope,
            job::schema::TABLES
                .into_iter()
                .map(|(name, sql)| (name, sql, None))
                .collect(),
        )
        .await?;
        let owner = gate.begin(scope).await?;
        gate.execute(
            scope,
            Sql::same("LOCK TABLE _dever_job IN ACCESS EXCLUSIVE MODE"),
            vec![],
        )
        .await?;
        let worker = job::start(
            scope,
            database,
            None,
            config(),
            &ENTRIES,
            vec![],
            |_, executor, _| async move { Ok(executor) },
        )?;
        let mut observer = admin.acquire().await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let killed = observer
                    .query_one(
                        scope,
                        Sql::same(
                            "SELECT pg_terminate_backend(pid, 1000) FROM pg_stat_activity
                     WHERE datname=current_database() AND application_name='dever_worker_disconnect'
                     AND wait_event_type='Lock'",
                        ),
                        vec![],
                        |row| row.get::<bool>(0),
                    )
                    .await?;
                if killed == Some(true) {
                    return Ok::<_, Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker did not reach a blocked claim")?;
        gate.finish(scope, owner, true).await?;
        job::enqueue(&mut gate, scope, submission("after-disconnect", 0), 0).await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while state(&admin, scope).await != [("completed".into(), 1)] {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, Error>(())
        })
        .await
        .expect("worker did not resume after disconnect")?;
        worker.stop(1000).await
    })
    .unwrap()
    .unwrap();
}

fn config() -> Config {
    Config {
        workers: 1,
        shutdown_ms: 30000,
        poll_ms: 1,
        lease_ms: 10000,
        retry_base_ms: 1,
        retry_max_ms: 5,
    }
}

#[test]
fn tenant_worker_checks_the_next_queue_before_waiting() {
    use dever_runtime::auth::tenant::{Schema, Settings, Storage};
    static SCHEMAS: [Schema; 1] = [Schema {
        all: &[],
        all_plans: &[],
        global: &[],
        global_plans: &[],
        tenant: &job::schema::TABLES,
        tenant_plans: &[None; job::schema::TABLES.len()],
    }];
    let root = tempfile::tempdir().unwrap();
    let database = serde_json::from_value(serde_json::json!({
        "type":"sqlite","path":"control.sqlite","tenant_directory":"tenants","max_connections":2
    }))
    .unwrap();
    let tenants = Settings {
        database: "default".into(),
        max_pools: 1,
        idle_timeout_ms: 1000,
    };
    task::run(true, 16, async |scope| {
        let storage = Storage::open(
            scope,
            root.path(),
            &[("default", &database)],
            &SCHEMAS,
            Some(&tenants),
            false,
            true,
        )
        .await?;
        storage.migrate_tenant(scope, 1).await?;
        storage.migrate_tenant(scope, 2).await?;
        let selected = storage.select_id(scope, 2).await.unwrap();
        let mut input = submission("second-only", 0);
        input.execution = &Execution::System { tenant: Some(2) };
        job::enqueue(&mut selected.model(0)?.acquire().await?, scope, input, 0).await?;
        drop(selected);
        let done = Arc::new(tokio::sync::Notify::new());
        let completed = done.clone();
        let worker = job::start_tenants(
            scope,
            storage.clone(),
            0,
            Config {
                poll_ms: 10_000,
                ..config()
            },
            &ENTRIES,
            vec![],
            move |claim, executor, _| {
                let completed = completed.clone();
                async move {
                    assert_eq!(claim.execution_tenant, 2);
                    completed.notify_one();
                    Ok(executor)
                }
            },
        )?;
        tokio::time::timeout(Duration::from_secs(4), done.notified())
            .await
            .expect("the first tenant is empty; the second must be checked before waiting");
        worker.stop(1000).await?;
        let selected = storage.select_id(scope, 2).await.unwrap();
        assert_eq!(
            state(selected.model(0)?, scope).await,
            [("completed".into(), 1)]
        );
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn worker_commits_success_rolls_back_failure_and_rechecks_declarations() {
    let file = File::new("job-worker");
    let other = File::new("job-worker-other");
    task::run(true, 64, async |scope| {
        let database = prepare(scope, &file).await;
        let other = prepare(scope, &other).await;
        database
            .acquire()
            .await?
            .execute(
                scope,
                Sql::same("CREATE TABLE effects(id TEXT PRIMARY KEY)"),
                vec![],
            )
            .await?;
        for key in [
            "success",
            "failure",
            "blocked",
            "panic",
            "literal-panic",
            "wrong-database",
        ] {
            job::enqueue(&mut database.acquire().await?, scope, submission(key, 0), 0).await?;
        }
        database
            .acquire()
            .await?
            .execute(
                scope,
                Sql::same("UPDATE _dever_job SET schema='old' WHERE task_key='blocked'"),
                vec![],
            )
            .await?;
        let calls = Arc::new(AtomicUsize::new(0));
        let called = calls.clone();
        let worker = job::start(
            scope,
            database.clone(),
            None,
            config(),
            &ENTRIES,
            vec![],
            move |claim, mut executor, scope| {
                let calls = called.clone();
                let other = other.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let keys = executor
                        .query(
                            &scope,
                            Sql::same("SELECT task_key FROM _dever_job WHERE id=$1"),
                            vec![Parameter::Text(claim.id.clone())],
                            |row| row.get::<String>(0),
                        )
                        .await
                        .map_err(Failure::handler)?;
                    executor
                        .execute(
                            &scope,
                            Sql::same("INSERT INTO effects VALUES ($1)"),
                            vec![Parameter::Text(claim.id.clone())],
                        )
                        .await
                        .map_err(Failure::handler)?;
                    if keys[0] == "failure" {
                        return Err(Failure::handler("actual business failure"));
                    }
                    if keys[0] == "wrong-database" {
                        // 业务写入仍在原事务中；错误归属必须阻止确认并回滚该写入。
                        drop(executor);
                        return other.acquire().await.map_err(Failure::handler);
                    }
                    if keys[0] == "literal-panic" {
                        panic!("actual literal handler fault");
                    }
                    assert_ne!(keys[0], "panic", "actual handler fault");
                    Ok(executor)
                }
            },
        )?;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let rows = state(&database, scope).await;
                if rows
                    .iter()
                    .all(|(state, _)| matches!(state.as_str(), "completed" | "dead" | "blocked"))
                {
                    break;
                }
                task::sleep(2).await.unwrap();
            }
        })
        .await
        .unwrap();
        worker.stop(1000).await?;
        assert_eq!(calls.load(Ordering::SeqCst), 11);
        let counts = database
            .acquire()
            .await?
            .query(
                scope,
                Sql::same("SELECT COUNT(*) FROM effects"),
                vec![],
                |row| row.get::<i64>(0),
            )
            .await?;
        assert_eq!(counts, [1]);
        let mut states = state(&database, scope).await;
        states.sort();
        assert_eq!(
            states,
            [
                ("blocked".into(), 1),
                ("blocked".into(), 1),
                ("completed".into(), 1),
                ("dead".into(), 3),
                ("dead".into(), 3),
                ("dead".into(), 3)
            ]
        );
        let causes = database
            .acquire()
            .await?
            .query(
                scope,
                Sql::same("SELECT task_key,error FROM _dever_job WHERE task_key<>'success' ORDER BY task_key"),
                vec![],
                |row| Ok((row.get::<String>(0)?, row.get::<String>(1)?)),
            )
            .await?;
        for ((key, cause), (expected, message)) in causes.iter().zip([
            ("blocked", "queued Job no longer matches"),
            ("failure", "actual business failure"),
            ("literal-panic", "actual literal handler fault"),
            ("panic", "actual handler fault"),
            ("wrong-database", "handler returned a different database"),
        ]) {
            assert_eq!(key, expected);
            assert!(cause.contains(message), "{cause}");
        }
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn shutdown_cancels_and_joins_a_running_handler_before_returning() {
    let file = File::new("job-stop");
    task::run(true, 32, async |scope| {
        let database = prepare(scope, &file).await;
        job::enqueue(
            &mut database.acquire().await?,
            scope,
            submission("stop", 0),
            0,
        )
        .await?;
        let entered = Arc::new(tokio::sync::Notify::new());
        let signal = entered.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let used = active.clone();
        struct Guard(Arc<AtomicUsize>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let worker = job::start(
            scope,
            database.clone(),
            None,
            config(),
            &ENTRIES,
            vec![],
            move |_, executor, scope| {
                let (signal, used) = (signal.clone(), used.clone());
                async move {
                    used.fetch_add(1, Ordering::SeqCst);
                    let _guard = Guard(used.clone());
                    let (started, ready) = tokio::sync::oneshot::channel();
                    let _child = scope
                        .spawn_blocking(move || {
                            used.fetch_add(1, Ordering::SeqCst);
                            let _guard = Guard(used);
                            started.send(()).unwrap();
                            std::thread::sleep(Duration::from_millis(60));
                        })
                        .unwrap();
                    ready.await.unwrap();
                    signal.notify_one();
                    std::future::pending::<()>().await;
                    Ok(executor)
                }
            },
        )?;
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        assert!(worker.stop(10).await.is_err());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        // 未确认的任务仍为 running，下一次租约到期后才可以重领。
        assert_eq!(state(&database, scope).await, [("running".into(), 1)]);
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn handler_deadline_drains_blocking_descendants_before_retrying() {
    static SHORT: [Entry; 1] = [Entry {
        target: "content.article.publish",
        schema: "v1",
        policy: Policy {
            retries: 2,
            timeout_ms: 100,
        },
        long: false,
    }];
    for completes in [false, true] {
        let file = File::new(if completes {
            "job-deadline-cleanup"
        } else {
            "job-deadline-descendants"
        });
        task::run(true, 32, async |scope| {
            let database = prepare(scope, &file).await;
            database
                .acquire()
                .await?
                .execute(
                    scope,
                    Sql::same("CREATE TABLE effects(value INTEGER)"),
                    vec![],
                )
                .await?;
            let mut input = submission("timeout", 0);
            input.policy = SHORT[0].policy;
            job::enqueue(&mut database.acquire().await?, scope, input, 0).await?;
            let active = Arc::new(AtomicUsize::new(0));
            let calls = Arc::new(AtomicUsize::new(0));
            let (used, called) = (active.clone(), calls.clone());
            let worker = job::start(
                scope,
                database.clone(),
                None,
                config(),
                &SHORT,
                vec![],
                move |_, mut executor, scope| {
                    let (used, called) = (used.clone(), called.clone());
                    async move {
                        // 下一次处理必须发生在前次真实阻塞工作退出之后。
                        assert_eq!(used.load(Ordering::SeqCst), 0);
                        called.fetch_add(1, Ordering::SeqCst);
                        executor
                            .execute(&scope, Sql::same("INSERT INTO effects VALUES (1)"), vec![])
                            .await
                            .map_err(Failure::handler)?;
                        let (started, ready) = tokio::sync::oneshot::channel();
                        let _child = scope
                            .spawn_blocking(move || {
                                used.fetch_add(1, Ordering::SeqCst);
                                started.send(()).unwrap();
                                std::thread::sleep(Duration::from_millis(180));
                                used.fetch_sub(1, Ordering::SeqCst);
                            })
                            .unwrap();
                        ready.await.unwrap();
                        if !completes {
                            std::future::pending::<()>().await;
                        }
                        Ok(executor)
                    }
                },
            )?;
            tokio::time::timeout(Duration::from_secs(3), async {
                while state(&database, scope).await != [("dead".into(), 2)] {
                    task::sleep(2).await.unwrap();
                }
            })
            .await
            .unwrap();
            worker.stop(1000).await?;
            assert_eq!(active.load(Ordering::SeqCst), 0);
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(
                database
                    .acquire()
                    .await?
                    .query_one(
                        scope,
                        Sql::same("SELECT COUNT(*) FROM effects"),
                        vec![],
                        |row| row.get::<i64>(0)
                    )
                    .await?,
                Some(0)
            );
            Ok::<_, Error>(())
        })
        .unwrap()
        .unwrap();
    }
}
