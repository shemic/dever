//! 独立 Worker 在一个池预算中轮询多个物理租户，不混入 HTTP 并发竞争。
use super::*;
use dever_runtime::{auth::tenant::Backend, database::Database, database::config::Config, task};

#[test]
fn tenant_cron_worker_releases_the_previous_pool_before_switching() {
    exercise(
        "job-tenant-one-pool",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        false,
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_tenant_cron_worker_with_one_pool() {
    exercise(
        "job-tenant-one-pool-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","tenant_database_prefix":"dever_job_cron_tenant","max_connections":2}),
        false,
    );
}

#[test]
fn tenant_cron_worker_runs_an_embedded_external_adapter_and_cleans_up() {
    exercise(
        "job-tenant-external",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        true,
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_tenant_cron_worker_with_an_embedded_external_adapter() {
    exercise(
        "job-tenant-external-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","tenant_database_prefix":"dever_job_cron_external","max_connections":2}),
        true,
    );
}

fn exercise(name: &str, database: serde_json::Value, external: bool) {
    let app = if external {
        "flow tick() ()\n| step | kind | do |\n| label | flow | demo.service.app.echo(\"tick\") |\n| - | flow | record(label) |\ntransaction flow record(label: Text) ()\n| step | kind | do |\n| - | data | data.create({label=label}) |"
    } else {
        "flow tick() ()\n| step | kind | do |\n| - | data | data.create({label=\"tick\"}) |"
    };
    let root = project(
        name,
        app,
        &format!(
            "{}job tick() retry(1) timeout(1000) = app.tick\nschedule minute = \"* * * * *\" = app.tick",
            if external { "long " } else { "" }
        ),
    );
    let service = root.join("module/demo/service");
    if external {
        fs::create_dir_all(&service).unwrap();
        fs::write(service.join("port.dever"), "echo(value: Text) (out: Text)").unwrap();
        fs::write(
            service.join("adapter.dever"),
            "external exec \"bin/worker\" {}",
        )
        .unwrap();
        write_source(service.join("app/main.dever"), "flow echo(value: Text) (out: Text)\n| step | kind | do |\n| out | port | port.echo(value) |").unwrap();
        crate::port::worker::executable(&service);
    }
    write_source(
        root.join("module/demo/work/data/main.dever"),
        "type Work {label:Text}",
    )
    .unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        serde_json::json!({"database":{"default":database},
        "tenant":{"database":"default","max_pools":1,"idle_timeout_ms":1000},
        "job":{"workers":1,"poll_ms":5,"lease_ms":10000,"shutdown_ms":5000}})
        .to_string(),
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    if external {
        // 两个物理租户都必须从程序内嵌镜像启动，不依赖源码目录中的可执行文件。
        fs::remove_file(service.join("bin/worker")).unwrap();
    }
    let resources = root.join("runtime-resources");
    fs::create_dir(&resources).unwrap();
    let call = |name: &str, input: Option<&str>| {
        let mut command = Command::new(&artifact.binary);
        command.arg("--config").arg(&config).arg(name);
        if let Some(input) = input {
            command.arg(input);
        }
        success(command.output().unwrap())
    };
    call("migrate", None);
    for id in 1..=2 {
        call(
            "dever.tenant.migrate",
            Some(&format!(r#"{{"tenant":{id}}}"#)),
        );
    }
    let database: Config = serde_json::from_value(database).unwrap();
    assert_eq!(snapshot(&root, &database), vec![(0, 0, 0, 0, 0); 2]);
    let mut worker = Worker(
        Command::new(&artifact.binary)
            .env("TMPDIR", &resources)
            .arg("--config")
            .arg(&config)
            .arg("worker")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = worker.0.try_wait().unwrap() {
            let mut message = String::new();
            std::io::Read::read_to_string(worker.0.stderr.as_mut().unwrap(), &mut message).unwrap();
            panic!("worker exited {status}: {message}");
        }
        if snapshot(&root, &database).iter().all(|counts| counts.0 > 0) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "cron did not execute in both tenants"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        Command::new("sh")
            .args([
                "-c",
                "kill -TERM \"$1\"",
                "worker-stop",
                &worker.0.id().to_string()
            ])
            .status()
            .unwrap()
            .success()
    );
    let status = worker.0.wait().unwrap();
    let mut diagnostics = String::new();
    std::io::Read::read_to_string(worker.0.stderr.as_mut().unwrap(), &mut diagnostics).unwrap();
    assert!(status.success(), "{status}: {diagnostics}");
    assert_eq!(fs::read_dir(&resources).unwrap().count(), 0);
    // 停止排空后核对任务、cron 去重记录、业务行及租户归属，不假定测试不会跨分钟。
    for (completed, jobs, effects, occurrences, invalid) in snapshot(&root, &database) {
        assert!(completed > 0);
        assert_eq!(
            (jobs, effects, occurrences, invalid),
            (completed, completed, completed, 0)
        );
    }
}

fn snapshot(root: &Path, config: &Config) -> Vec<(i64, i64, i64, i64, i64)> {
    task::run(true, 8, async |scope| {
        // 独立读连接不持有 Worker 进程内的缓存租约。
        let backend = config.tenant_backend(root, scope, false, &[config]).await?;
        let mut counts = Vec::new();
        for tenant in 1..=2 {
            let database = match &backend {
                Backend::Sqlite {
                    directory,
                    options,
                    cache_size_kib,
                } => {
                    Database::sqlite(
                        &directory.join(format!("{tenant}.sqlite")),
                        false,
                        *options,
                        *cache_size_kib,
                    )
                    .await?
                }
                Backend::Postgres {
                    config,
                    tls,
                    prefix,
                    options,
                } => {
                    let mut config = config.as_ref().clone();
                    config.dbname(format!("{prefix}_{tenant}"));
                    Database::postgres(config, tls.clone(), *options).await?
                }
            };
            let row = database
                .acquire()
                .await?
                .query_one(
                    scope,
                    dever_runtime::database::Sql::same(
                        "SELECT (SELECT count(*) FROM _dever_job WHERE state='completed'),
                 (SELECT count(*) FROM _dever_job), (SELECT count(*) FROM demo_work),
                 (SELECT count(*) FROM _dever_job_occurrence),
                 (SELECT count(*) FROM _dever_job WHERE execution_tenant<>$1) +
                 (SELECT count(*) FROM demo_work WHERE label<>'tick')",
                    ),
                    vec![dever_runtime::database::Parameter::Integer(tenant)],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .await?
                .unwrap();
            counts.push(row);
        }
        Ok::<_, dever_runtime::database::Error>(counts)
    })
    .unwrap()
    .unwrap()
}
