use super::*;
use std::time::{Duration, Instant};
mod tenants;

fn project(name: &str, app: &str, api: &str) -> PathBuf {
    let root = directory(name);
    let domain = root.join("module/demo/work");
    fs::create_dir_all(&domain).unwrap();
    write_source(domain.join("app/main.dever"), app).unwrap();
    fs::write(domain.join("api.dever"), api).unwrap();
    root
}

#[test]
fn generated_job_queue_and_worker_commit_or_rollback_the_same_database_transaction() {
    exercise_queue(
        "job-native",
        serde_json::json!({"type":"sqlite","path":"data/job.db","max_connections":2}),
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_job_queue_and_worker() {
    let url = std::env::var("DEVER_TEST_POSTGRES").expect("isolated PostgreSQL test connection");
    exercise_queue(
        "job-postgres-native",
        serde_json::json!({"type":"postgres","url":url,"tls":"disabled","max_connections":2}),
    );
}

fn exercise_queue(name: &str, database_config: serde_json::Value) {
    let root = project(
        name,
        r#"
type Payload { label: Text, accept: Bool }
type Submission { key: Text, payload: Payload }
flow submitMany(inputs: List<Submission>) (out: List<Id>)
| step | kind | do |
| out | calc | enqueueMany(job.save, inputs) |
flow rollbackMany(inputs: List<Submission>, accept: Bool) ()
| step | kind | do |
| - | calc | enqueueMany(job.save, inputs) |
| - | check | accept else Invalid |
flow submit(input: Payload, key: Text) (out: Id)
| step | kind | do |
| out | calc | enqueue(job.save, input, key) |
flow submitLong(input: Payload, key: Text) (out: Id)
| step | kind | do |
| out | calc | enqueue(job.longSave, input, key) |
flow submitSlow(input: Payload, key: Text) (out: Id)
| step | kind | do |
| out | calc | enqueue(job.slowSave, input, key) |
transaction flow stage(input: Payload) ()
| step | kind | do |
| - | data | data.create({label = input.label}) |
flow longHandle(input: Payload) ()
| step | kind | do |
| label | port | port.echo(input.label) |
| - | flow | stage(Payload {label=label,accept=input.accept}) |
| - | check | input.accept else Invalid |
flow slowHandle(input: Payload) ()
| step | kind | do |
| - | flow | stage(input) |
| - | port | port.hang() |
flow delayed(input: Payload, key: Text, at: DateTime) (out: Id)
| step | kind | do |
| out | calc | enqueueAt(job.save, input, key, at) |
flow rolledBack(input: Payload, key: Text) ()
| step | kind | do |
| - | calc | enqueue(job.save, input, key) |
| - | check | input.accept else Invalid |
flow handle(input: Payload) ()
| step | kind | do |
| - | data | data.create({label = input.label}) |
| - | check | input.accept else Invalid |
flow count() (out: Int)
| step | kind | do |
| out | data | data.count() |
"#,
        "job save(input: app.Payload) retry(1) timeout(1000) = app.handle\nlong job longSave(input: app.Payload) retry(1) timeout(1000) = app.longHandle\nlong job slowSave(input: app.Payload) retry(1) timeout(1000) = app.slowHandle\ncmd submitSlow = app.submitSlow\ncmd submitLong = app.submitLong\ncmd submit = app.submit\ncmd submitMany = app.submitMany\ncmd rollbackMany = app.rollbackMany\ncmd delayed = app.delayed\ncmd rolledBack = app.rolledBack\ncmd count = app.count",
    );
    write_source(
        root.join("module/demo/work/data/main.dever"),
        "type Work { label: Text unique }",
    )
    .unwrap();
    let domain = root.join("module/demo/work");
    fs::write(
        domain.join("port.dever"),
        "hang() ()\necho(value: Text) (out: Text)",
    )
    .unwrap();
    fs::write(
        domain.join("adapter.dever"),
        "external exec \"bin/worker\" {}",
    )
    .unwrap();
    crate::port::worker::executable(&domain);
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(&config,serde_json::json!({"database":{"default":database_config},"job":{"workers":1,"poll_ms":1,"lease_ms":10000,"shutdown_ms":5000}}).to_string()).unwrap();
    let (loaded, program) = analyze(&root);
    assert_eq!(program.jobs.len(), 3);
    let formatted = dever::compiler::format::format(&loaded.declarations);
    assert!(formatted.contains("job save(input: app.Payload) retry(1) timeout(1000) = app.handle"));
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    fs::remove_file(domain.join("bin/worker")).unwrap();
    let resources = root.join("runtime-resources");
    fs::create_dir(&resources).unwrap();
    let call = |name: &str, input: serde_json::Value| {
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .args([name, &input.to_string()])
            .output()
            .unwrap()
    };
    success(
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .arg("migrate")
            .output()
            .unwrap(),
    );
    let payload = serde_json::json!({"input":{"label":"success","accept":true},"key":"same"});
    let first = success(call("demo.work.submit", payload.clone()));
    assert_eq!(first, success(call("demo.work.submit", payload)));
    let item = |key: &str| serde_json::json!({"key":key,"payload":{"label":"batch","accept":true}});
    let data = |output: String| {
        serde_json::from_str::<serde_json::Value>(&output).unwrap()["data"].clone()
    };
    let first_id = data(first);
    assert_eq!(
        data(success(call(
            "demo.work.submitMany",
            serde_json::json!({"inputs":[]})
        ))),
        serde_json::json!([])
    );
    assert_eq!(
        data(success(call(
            "demo.work.submitMany",
            serde_json::json!({"inputs":[item("same"),item("same")]})
        ))),
        serde_json::json!([first_id.clone(), first_id])
    );
    assert!(
        !call(
            "demo.work.submitMany",
            serde_json::json!({"inputs":[item("invalid-batch"),item("")]})
        )
        .status
        .success()
    );
    assert!(
        !call(
            "demo.work.rollbackMany",
            serde_json::json!({"inputs":[item("outer-rollback")],"accept":false})
        )
        .status
        .success()
    );
    success(call(
        "demo.work.submit",
        serde_json::json!({"input":{"label":"failure","accept":false},"key":"bad"}),
    ));
    assert!(
        !call(
            "demo.work.rolledBack",
            serde_json::json!({"input":{"label":"rolled back","accept":false},"key":"rollback"})
        )
        .status
        .success()
    );
    success(call(
        "demo.work.delayed",
        serde_json::json!({"input":{"label":"future","accept":true},"key":"future","at":"2099-01-01T00:00:00Z"}),
    ));
    success(call(
        "demo.work.submitLong",
        serde_json::json!({"input":{"label":"long failure","accept":false},"key":"long"}),
    ));
    success(call(
        "demo.work.submitSlow",
        serde_json::json!({"input":{"label":"timed out","accept":true},"key":"slow"}),
    ));
    let database_config: dever_runtime::database::config::Config =
        serde_json::from_value(database_config).unwrap();
    let snapshot = || {
        dever_runtime::task::run(true, 8, async |scope| {
            let database = database_config.open(&root, false).await.unwrap();
            database
                .acquire()
                .await
                .unwrap()
                .query(
                    scope,
                    "SELECT task_key,state,error FROM _dever_job ORDER BY task_key".into(),
                    vec![],
                    |row| {
                        Ok((
                            row.get::<String>(0)?,
                            row.get::<String>(1)?,
                            row.get::<Option<String>>(2)?,
                        ))
                    },
                )
                .await
        })
        .unwrap()
        .unwrap()
    };
    assert_eq!(snapshot().len(), 5);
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
    let mut external_pids = Vec::<u32>::new();
    loop {
        if external_pids.is_empty() {
            let pid = worker.0.id();
            external_pids = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
                .unwrap()
                .split_whitespace()
                .map(|pid| pid.parse().unwrap())
                .collect();
        }
        let rows = snapshot();
        if rows
            .iter()
            .any(|(key, state, _)| key == "same" && state == "completed")
            && rows
                .iter()
                .any(|(key, state, _)| key == "bad" && state == "dead")
            && rows
                .iter()
                .any(|(key, state, _)| key == "long" && state == "dead")
            && rows.iter().any(|(key, state, cause)| {
                key == "slow"
                    && state == "dead"
                    && cause
                        .as_deref()
                        .is_some_and(|cause| cause.contains("handler deadline expired"))
            })
        {
            break;
        }
        if let Some(status) = worker.0.try_wait().unwrap() {
            let mut message = String::new();
            std::io::Read::read_to_string(worker.0.stderr.as_mut().unwrap(), &mut message).unwrap();
            panic!("worker exited {status}: {message}");
        }
        assert!(Instant::now() < deadline, "Job did not complete: {rows:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    // 取消已完成的请求后，根入口仍可复用空闲会话处理下一次真实调用。
    success(call(
        "demo.work.submitLong",
        serde_json::json!({"input":{"label":"after timeout","accept":true},"key":"after"}),
    ));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !snapshot()
        .iter()
        .any(|(key, state, _)| key == "after" && state == "completed")
    {
        assert!(
            Instant::now() < deadline,
            "Worker did not recover after Job timeout"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let result: serde_json::Value =
        serde_json::from_str(&success(call("demo.work.count", serde_json::json!({})))).unwrap();
    // long Job 的独立事务已提交；后续外部调用失败或超时不能撤掉该事务。
    assert_eq!(result["data"], 4);
    assert!(!external_pids.is_empty(), "external Worker never started");
    assert!(
        snapshot()
            .iter()
            .any(|(key, state, _)| key == "future" && state == "pending")
    );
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
    for pid in external_pids {
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "Worker {pid} survived owner shutdown"
        );
    }
    assert_eq!(fs::read_dir(&resources).unwrap().count(), 0);
}

struct Worker(std::process::Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn job_declarations_and_long_transaction_boundaries_are_checked() {
    for (index, app, api) in [
        (
            0,
            "handle() () {}",
            "job save() retry(0) timeout(1000) = app.handle",
        ),
        (
            1,
            "handle() (out:Int) {out=1}",
            "job save() retry(1) timeout(1000) = app.handle",
        ),
        (
            2,
            "handle(input:Text) () {}",
            "job save(input:Int) retry(1) timeout(1000) = app.handle",
        ),
        (
            3,
            "handle() () {}\nflow submit() (out:Id)\n| step | kind | do |\n| out | calc | enqueue(job.save,\"key\") |",
            "job save() retry(1) timeout(1000) = app.handle\nlong cmd submit = app.submit",
        ),
        (
            4,
            "handle() () {}",
            "job save() retry(1) timeout(1000) = app.handle\njob save() retry(1) timeout(1000) = app.handle",
        ),
    ] {
        let root = project(&format!("job-invalid-{index}"), app, api);
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(
            program::check(&loaded.declarations, &loaded.modules).is_err(),
            "{api}"
        );
    }
}

#[test]
fn schedule_without_commands_executes_a_zero_input_job_and_drains_on_termination() {
    let root = project(
        "job-schedule-native",
        "tick() () {}",
        "job tick() retry(1) timeout(1000) = app.tick\nschedule minute = \"* * * * *\" = app.tick",
    );
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(&config,r#"{"database":{"create":true,"default":{"type":"sqlite","path":"data/schedule.db","max_connections":2}},"job":{"workers":1,"poll_ms":1,"lease_ms":10000,"shutdown_ms":5000}}"#).unwrap();
    let (loaded, program) = analyze(&root);
    assert_eq!(program.jobs[0].cron.as_deref(), Some("* * * * *"));
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let mut worker = Worker(
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .arg("worker")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let database_path = root.join("data/schedule.db");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let completed = dever_runtime::task::run(true, 8, async |scope| {
            if !database_path.is_file() {
                return Ok(0);
            }
            let database = dever_runtime::database::Database::sqlite(
                &database_path,
                false,
                dever_runtime::database::Options {
                    max_page_size: 100,
                    max_connections: 1,
                    wait_timeout: Duration::from_secs(5),
                    io_timeout: Duration::from_secs(10),
                },
                None,
            )
            .await
            .unwrap();
            let mut executor = database.acquire().await?;
            let prepared = executor
                .query(
                    scope,
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='_dever_job')".into(),
                    vec![],
                    |row| row.get::<i64>(0),
                )
                .await?[0]
                != 0;
            if !prepared {
                return Ok(0);
            }
            executor
                .query(
                    scope,
                    "SELECT count(*) FROM _dever_job WHERE state='completed'".into(),
                    vec![],
                    |row| row.get::<i64>(0),
                )
                .await
                .map(|counts| counts[0])
        })
        .unwrap()
        .unwrap();
        if completed > 0 {
            break;
        }
        if let Some(status) = worker.0.try_wait().unwrap() {
            let mut message = String::new();
            std::io::Read::read_to_string(worker.0.stderr.as_mut().unwrap(), &mut message).unwrap();
            panic!("worker exited {status}: {message}");
        }
        assert!(Instant::now() < deadline, "schedule did not execute");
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
    assert!(worker.0.wait().unwrap().success());
    for cron in ["* * * * * *", "* * * * 7", "invalid"] {
        fs::write(root.join("module/demo/work/api.dever"),format!("job tick() retry(1) timeout(1000) = app.tick\nschedule minute = {cron:?} = app.tick")).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(program::check(&loaded.declarations, &loaded.modules).is_err());
    }
}
