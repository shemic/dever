//! 两个真实进程共用 PostgreSQL，核对跨实例读写、撤权和租约接手。
use super::*;
use dever_runtime::{
    database::{Error, Parameter, Sql, config::Config},
    task,
};

pub(super) fn start_second(
    root: &Path,
    binary: &Path,
    settings: &Path,
    mut settings_value: serde_json::Value,
) -> Server {
    let (_, port, _) = config(root);
    let path = settings.with_file_name("replica.json");
    settings_value["http"]["port"] = port.into();
    fs::write(&path, settings_value.to_string()).unwrap();
    Server::mode(binary, &path, port, "all")
}

pub(super) fn exercise(
    root: &Path,
    binary: &Path,
    settings: &Path,
    port: u16,
    [tenant_one, tenant_two]: [&str; 2],
    command: impl Fn(&str, Option<&str>) -> std::process::Output,
) {
    const COUNT: &str = "/demo/service/front/main/count";
    const CREATE: &str = "/demo/service/front/main/create";
    const SUBMIT: &str = "/demo/service/front/main/submit";
    let settings_value: serde_json::Value =
        serde_json::from_slice(&fs::read(settings).unwrap()).unwrap();
    let database: Config =
        serde_json::from_value(settings_value["database"]["default"].clone()).unwrap();
    let mut first = Server::mode(binary, settings, port, "all");
    let second = start_second(root, binary, settings, settings_value);

    for (writer, reader, headers) in [(&first, &second, tenant_one), (&second, &first, tenant_two)]
    {
        let (status, body) = writer.call(
            "POST",
            CREATE,
            r#"{"title":"initial","accept":true}"#,
            headers,
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(reader.call("GET", COUNT, "", headers).1["data"], 1);
    }
    let component = |enabled| {
        success(command(
            "dever.tenant.component",
            Some(&serde_json::json!({"tenant":1,"component":"demo","enabled":enabled}).to_string()),
        ));
    };
    component(false);
    for server in [&first, &second] {
        assert_eq!(server.call("GET", COUNT, "", tenant_one).0, 403);
        assert_eq!(server.call("GET", COUNT, "", tenant_two).1["data"], 1);
    }
    component(true);

    let submit = |server: &Server, title| {
        let (status, body) = server.call(
            "POST",
            SUBMIT,
            &serde_json::json!({"title":title}).to_string(),
            tenant_one,
        );
        assert_eq!(status, 200, "{body}");
        body["data"].as_str().unwrap().to_owned()
    };
    task::run(true, 8, async |scope| {
        let backend = database
            .tenant_backend(root, scope, false, &[&database])
            .await?;
        let database = recovery::physical_database(&backend, 1).await?;
        let mut gate = database.acquire().await?;
        let owner = gate.begin(scope).await?;
        // 在数据库中暂缓业务写入，等两个 worker 都确实领取后再中断其中一个。
        gate.execute(
            scope,
            Sql::same("LOCK TABLE demo_service IN SHARE MODE"),
            vec![],
        )
        .await?;
        let left = submit(&first, "from-first");
        let right = submit(&second, "from-second");
        assert_ne!(left, right);
        // 幂等键只合并待执行或执行中的任务；两个端口必须返回同一个 ID。
        assert_eq!(submit(&second, "from-first"), left);
        assert_eq!(submit(&first, "from-second"), right);
        let mut probe = database.acquire().await?;
        let mut ids = [left, right];
        ids.sort_unstable();
        for state in ["running", "completed"] {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let jobs = probe
                    .query(
                        scope,
                        Sql::same("SELECT id, attempt FROM _dever_job WHERE state=$1 ORDER BY id"),
                        vec![Parameter::Text(state.into())],
                        |row| Ok((row.get::<String>(0)?, row.get::<i64>(1)?)),
                    )
                    .await?;
                if jobs.len() == 2 {
                    assert!(jobs.iter().map(|(id, _)| id).eq(&ids), "{jobs:?}");
                    let mut attempts = [jobs[0].1, jobs[1].1];
                    attempts.sort_unstable();
                    assert_eq!(attempts, if state == "running" { [1, 1] } else { [1, 2] });
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "replicas did not reach {state}: {jobs:?}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if state == "running" {
                first.child.kill().unwrap();
                assert!(!first.child.wait().unwrap().success());
                assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
                gate.finish(scope, owner, true).await?;
            }
        }
        let rows = probe
            .query(
                scope,
                Sql::same("SELECT title FROM demo_service ORDER BY title"),
                vec![],
                |row| row.get::<String>(0),
            )
            .await?;
        assert_eq!(rows, ["from-first", "from-second", "initial"]);
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(second.call("GET", COUNT, "", tenant_one).1["data"], 3);
    assert_eq!(second.call("GET", COUNT, "", tenant_two).1["data"], 1);
    second.stop();
}
