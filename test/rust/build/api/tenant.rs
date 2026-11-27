use super::*;
use dever_runtime::{
    auth::{Claims, Provider},
    value::{calendar::DateTime, secret::Secret},
};
mod cmd;
mod load;
mod recovery;
mod replicas;

enum Run {
    Standard,
    Named,
    Load(load::Config),
    Replicas,
}

#[test]
fn generated_tenant_http_and_jobs_keep_physical_storage_and_live_permissions() {
    exercise(
        "api-tenant",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Standard,
    );
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_tenant_http_and_jobs() {
    exercise(
        "api-tenant-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","tenant_database_prefix":"dever_tenant_api","max_connections":3}),
        Run::Standard,
    );
}
#[test]
fn generated_named_tenant_job_authorizes_without_cross_database_transaction() {
    exercise(
        "api-tenant-named",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Named,
    );
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_named_tenant_http_and_jobs() {
    exercise(
        "api-tenant-named-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","tenant_database_prefix":"dever_tenant_api","max_connections":3}),
        Run::Named,
    );
}
#[test]
fn generated_concurrent_tenant_http_and_jobs_keep_complete_data_isolated() {
    exercise(
        "api-tenant-concurrent",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Load(load::Config::smoke()),
    );
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_concurrent_tenant_http_and_jobs_keep_complete_data_isolated() {
    exercise(
        "api-tenant-postgres-concurrent",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":3}),
        Run::Load(load::Config::smoke()),
    );
}
#[test]
#[ignore = "release capacity workload with 32 tenants and 1048576 stored records"]
fn large_project_tenant_capacity() {
    exercise(
        "api-tenant-capacity",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Load(load::Config::capacity()),
    );
}
#[test]
#[ignore = "bounded backlog reproduction with the same 32-tenant release workload"]
fn large_project_tenant_burst() {
    exercise(
        "api-tenant-burst",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Load(load::Config::burst()),
    );
}
#[test]
#[ignore = "two-minute contention diagnostic under the one-hour CPU and memory budget"]
fn large_project_tenant_contention() {
    exercise(
        "api-tenant-contention",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2}),
        Run::Load(load::Config::contention()),
    );
}
#[test]
#[ignore = "one-hour release workload with 32 tenants and 1048576 stored records"]
fn large_project_tenant_http_and_jobs() {
    exercise(
        "api-tenant-large",
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2,"cache_size_kib":64}),
        Run::Load(load::Config::large()),
    );
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_replicas_share_tenants_and_recover_an_abandoned_job() {
    exercise(
        "api-tenant-postgres-replicas",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":3}),
        Run::Replicas,
    );
}

#[test]
#[ignore = "two-minute probe of the million-row PostgreSQL replica workload"]
fn large_project_pg_replica_probe() {
    postgres_replica_load(
        "api-tenant-postgres-replica-probe",
        load::Config::replica_probe(),
    );
}

#[test]
#[ignore = "one-hour release workload using two isolated PostgreSQL-backed replicas"]
fn large_project_pg_replica_soak() {
    postgres_replica_load(
        "api-tenant-postgres-replica-soak",
        load::Config::replica_soak(),
    );
}

fn postgres_replica_load(name: &str, config: load::Config) {
    exercise(
        name,
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":3}),
        Run::Load(config),
    );
}

fn exercise(name: &str, mut database: serde_json::Value, run: Run) {
    let named = matches!(run, Run::Named);
    let (attempts, timeout) = if matches!(run, Run::Replicas) {
        (2, 10_000)
    } else {
        (1, 1_000)
    };
    // PostgreSQL 用例共用临时实例，控制库隔离之外，物理租户库也必须独立。
    if database["type"] == "postgres" {
        database["tenant_database_prefix"] =
            serde_json::json!(format!("{}_tenant", name.replace('-', "_")));
    }
    let root = project(
        name,
        r#"
type Payload {title:Text}
type Identity {id:Text,user_id:data.user.id?,tenant_id:data.tenant.id?}
flow verify(claims:dever.auth.Claims) (identity:Identity)
| step | kind | do |
| account | data | data.user.first(subject==claims.subject) |
| - | check | account!=null else Unauthorized |
| - | check | account.enabled else Unauthorized |
| tenant_slug | calc | claims.tenant |
| - | check | tenant_slug!=null else Unauthorized |
| tenant | data | data.tenant.first(slug==tenant_slug) |
| - | check | tenant!=null else Forbidden |
| identity | calc | Identity {id=claims.subject,user_id=account.id,tenant_id=tenant.id} |
flow create(title:Text,accept:Bool) (out:data.Service)
| step | kind | do |
| out | data | data.create({title=title}) |
| - | check | accept else Conflict |
flow count() (out:Int)
| step | kind | do |
| out | data | data.count() |
flow page() (out:data.Page)
| step | kind | do |
| out | data | data.page(order = id.asc, size = 10) |
flow submit(title:Text) (out:Id)
| step | kind | do |
| out | calc | enqueue(job.save,Payload {title=title},title) |
flow save(input:Payload) ()
| step | kind | do |
| - | data | data.create({title=input.title}) |
flow register(id:Uuid,accept:Bool) (key:Text)
| step | kind | do |
| key | flow | shared.access.register(id) |
| - | check | accept else Conflict |
flow remove(id:Uuid) ()
| step | kind | do |
| - | calc | dever.auth.removeCapability(id) |
flow grant(key:Text) ()
| step | kind | do |
| - | calc | dever.auth.saveRole("resource","Resource",false,[key]) |
flow role() (out:dever.auth.Role?)
| step | kind | do |
| out | calc | dever.auth.role("resource") |
flow permissions() (out:List<dever.auth.Permission>)
| step | kind | do |
| out | calc | dever.auth.currentPermissions() |
"#,
        &format!(
            "job save(input:app.Payload) retry({attempts}) timeout({timeout}) = app.save\npost create = app.create\nget count = app.count\nget page = app.page\npost submit = app.submit\npost register = app.register\npost remove = app.remove\npost grant = app.grant\nget role = app.role\nget permissions = app.permissions"
        ),
    );
    let domain = root.join("module/demo/service");
    if matches!(run, Run::Standard) {
        cmd::add(&domain);
    }
    let shared = root.join("module/shared/access");
    fs::create_dir_all(&shared).unwrap();
    write_source(shared.join("app/main.dever"), "flow register(id:Uuid) (key:Text)\n| step | kind | do |\n| key | calc | dever.auth.registerCapability(id) |").unwrap();
    fs::create_dir_all(domain.join("data")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    // 大分页的精确总数使用窄索引，避免反复读取包含正文的宽记录页。
    write_source(
        domain.join("data/main.dever"),
        "type Service {title:Text}\nindex(id)",
    )
    .unwrap();
    fs::write(domain.join("data/user.dever"),"global type User {subject:Text unique,enabled:Bool}\nseed {{subject=\"alice\",enabled=true}}").unwrap();
    fs::write(domain.join("data/tenant.dever"),"global type Tenant {slug:Text unique}\nseed {{slug=\"one\"},{slug=\"two\"},{slug=\"three\"}}").unwrap();
    fs::write(
        domain.join("data/owned.dever"),
        "type Owned {owner tenant_id:data.tenant.id = dever.auth.tenantId()\ntitle:Text}",
    )
    .unwrap();
    fs::write(domain.join("api/front/owned.dever"), "rest data.owned").unwrap();
    if named {
        write_source(
            domain.join("data/main.dever"),
            "database audit\ntype Service {title:Text}\nindex(id)",
        )
        .unwrap();
    }
    if named {
        let loaded = Project::load(&root).unwrap();
        let error = program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap();
        assert!(error.message.contains("queue database"), "{error}");
        let api = domain.join("api/front/main.dever");
        fs::write(
            &api,
            format!("database audit\n{}", fs::read_to_string(&api).unwrap()),
        )
        .unwrap();
    }
    super::super::upload::tenant_setup(&root);
    let (path, port, mut config) = config(&root);
    config["http"]["upload"] = serde_json::json!({"directory":"../upload-store"});
    config["database"] = serde_json::json!({"default":database});
    if named {
        let mut audit = database.clone();
        if audit["type"] == "sqlite" {
            audit["path"] = serde_json::json!("data/audit.db");
            audit["tenant_directory"] = serde_json::json!("data/audit_tenants");
        } else {
            // 使用本用例已有控制数据库作为 global 连接；租户数据仍有独立命名空间。
            audit["tenant_database_prefix"] =
                serde_json::json!(format!("{}_audit", name.replace('-', "_")));
        }
        config["database"]["audit"] = audit;
    }
    // HTTP 与 Worker 并发访问两个租户；小池顺序切换由独立 Worker 用例验证。
    config["tenant"] =
        serde_json::json!({"database":"default","max_pools":2,"idle_timeout_ms":1000});
    if named {
        config["tenant"]["max_pools"] = serde_json::json!(4);
    }
    if let Run::Load(load) = &run {
        config["tenant"]["max_pools"] = serde_json::json!(load.tenants);
        config["http"]["limits"] = serde_json::json!({"header_bytes":16384,"body_bytes":16777216,"timeout_ms":30000,"connections":load.http_connections,"http2":null});
    }
    // PostgreSQL 双实例各用两个 worker，三连接的租户池为前台或续租留一条。
    let workers = if matches!(run, Run::Load(load) if load.replica) {
        2
    } else {
        1
    };
    config["job"] =
        serde_json::json!({"workers":workers,"poll_ms":5,"lease_ms":10000,"shutdown_ms":5000});
    config["sites"]["front"]["auth"] = serde_json::json!("users");
    config["sites"]["front"]["origin"] = serde_json::json!("http://localhost");
    if matches!(run, Run::Replicas) {
        config["job"]["lease_ms"] = serde_json::json!(2000);
    }
    let ttl = if let Run::Load(load) = &run {
        (load.warmup_seconds + load.seconds) as i64 + 3600
    } else {
        3600
    };
    config["auth"] = serde_json::json!({"providers":{"users":{"verify":"demo.service.verify","jwtSecret":"01234567890123456789012345678901","ttlSeconds":ttl,"cookie":"session"}}});
    fs::write(&path, config.to_string()).unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    let (loaded, program) = analyze(&root);
    let profile = if matches!(run, Run::Load(_)) {
        Profile::Release
    } else {
        Profile::Dev
    };
    let artifact = build::build(&loaded, &program, "main", profile, None).unwrap();
    let binary = artifact.binary.clone();
    drop(artifact);
    let command = |name: &str, input: Option<&str>| {
        let mut command = Command::new(&binary);
        command.arg("--config").arg(&path).arg(name);
        if let Some(input) = input {
            command.arg(input);
        }
        command.output().unwrap()
    };
    success(command("migrate", None));
    let provider = Provider::new(
        "users".into(),
        Secret::from_input(b"01234567890123456789012345678901".to_vec()),
        ttl,
    )
    .unwrap();
    let headers = |tenant: &str| {
        let claims = Claims {
            subject: "alice".into(),
            session: "session".into(),
            site: "front".into(),
            tenant: Some(tenant.into()),
        };
        let cookie =
            dever_runtime::auth::request::Cookie::new("session".into(), "http://localhost")
                .unwrap()
                .issue(&provider, &claims, DateTime::now().unwrap().millis() / 1000)
                .unwrap();
        format!(
            "Cookie: {}\r\nOrigin: http://localhost\r\nContent-Type: application/json\r\n",
            std::str::from_utf8(&cookie.value)
                .unwrap()
                .split(';')
                .next()
                .unwrap()
        )
    };
    let first = headers("one");
    let second = headers("two");
    let third = headers("three");
    let count = "/demo/service/front/main/count";
    let create = "/demo/service/front/main/create";
    let server = Server::start(&binary, &path, port);
    super::super::upload::unauthorized(port, &root);
    assert_eq!(
        server.call("GET", count, "", &first).0,
        403,
        "unprepared tenant was accepted"
    );
    assert!(!root.join("data/tenants/1.sqlite").exists());
    for tenant in [1, 2] {
        let id = tenant.to_string();
        success(cli(&["tenant", "migrate", root.to_str().unwrap(), &id]));
        success(cli(&[
            "tenant",
            "owner",
            root.to_str().unwrap(),
            &id,
            "front",
            "1",
        ]));
        assert_eq!(
            server
                .call("GET", count, "", if tenant == 1 { &first } else { &second })
                .0,
            403,
            "Owner bypassed disabled component"
        );
        success(cli(&[
            "tenant",
            "component",
            "enable",
            root.to_str().unwrap(),
            &id,
            "demo",
        ]));
    }
    match run {
        Run::Load(load) => {
            server.stop();
            load::run(load, &root, &binary, &path, port, headers, command);
            return;
        }
        Run::Replicas => {
            server.stop();
            replicas::exercise(&root, &binary, &path, port, [&first, &second], command);
            return;
        }
        Run::Standard | Run::Named => {}
    }
    assert_eq!(
        server
            .call(
                "POST",
                create,
                r#"{"title":"rolled back","accept":false}"#,
                &first
            )
            .0,
        409
    );
    super::super::upload::tenant_isolation(&server, &root, &first, &second);
    let resource = "018f040a-785e-7000-8000-000000000001";
    let rest = "/demo/service/front/owned";
    let (status, created) = server.call("POST", rest, r#"{"title":"one only"}"#, &first);
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["data"]["tenant_id"], 1);
    assert_eq!(server.call("GET", rest, "", &second).1["data"]["total"], 0);
    assert_eq!(
        server
            .call("POST", rest, r#"{"title":"forged","tenant_id":2}"#, &first)
            .0,
        400
    );
    let (status, created) = server.call("POST", rest, r#"{"title":"two only"}"#, &second);
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["data"]["tenant_id"], 2);
    assert_eq!(
        server.call("GET", rest, "", &first).1["data"]["items"][0]["title"],
        "one only"
    );
    let key = format!("capability:demo.service.front.{resource}");
    let register = |accept| serde_json::json!({"id":resource,"accept":accept}).to_string();
    let permissions = |headers: &str| {
        server
            .call("GET", "/demo/service/front/main/permissions", "", headers)
            .1["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["key"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        server
            .call(
                "POST",
                "/demo/service/front/main/register",
                &register(false),
                &first
            )
            .0,
        409
    );
    assert!(!permissions(&first).contains(&key));
    let registered = server.call(
        "POST",
        "/demo/service/front/main/register",
        &register(true),
        &first,
    );
    assert_eq!(registered.0, 200);
    assert_eq!(registered.1["data"], key);
    assert!(permissions(&first).contains(&key));
    assert!(!permissions(&second).contains(&key));
    let grant = serde_json::json!({"key":key}).to_string();
    assert_eq!(
        server
            .call("POST", "/demo/service/front/main/grant", &grant, &second)
            .0,
        403
    );
    assert_eq!(
        server
            .call("POST", "/demo/service/front/main/grant", &grant, &first)
            .0,
        200
    );
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/role", "", &first)
            .1["data"]["permission_keys"],
        serde_json::json!([key])
    );
    assert_eq!(
        server
            .call(
                "POST",
                "/demo/service/front/main/remove",
                &serde_json::json!({"id":resource}).to_string(),
                &first
            )
            .0,
        200
    );
    assert!(!permissions(&first).contains(&key));
    assert_eq!(
        server
            .call(
                "POST",
                "/demo/service/front/main/register",
                &register(true),
                &first
            )
            .0,
        200
    );
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/role", "", &first)
            .1["data"]["permission_keys"],
        serde_json::json!([])
    );
    assert_eq!(server.call("GET", count, "", &first).1["data"], 0);
    assert_eq!(
        server
            .call("POST", create, r#"{"title":"one","accept":true}"#, &first)
            .0,
        200
    );
    assert_eq!(server.call("GET", count, "", &first).1["data"], 1);
    assert_eq!(server.call("GET", count, "", &second).1["data"], 0);
    assert_eq!(
        server
            .call(
                "POST",
                create,
                r#"{"title":"forged","accept":true,"tenant":2}"#,
                &first
            )
            .0,
        400
    );
    success(command(
        "dever.tenant.component",
        Some(r#"{"tenant":1,"component":"demo","enabled":false}"#),
    ));
    assert_eq!(server.call("GET", count, "", &first).0, 403);
    success(command(
        "dever.tenant.component",
        Some(r#"{"tenant":1,"component":"demo","enabled":true}"#),
    ));
    server.stop();
    recovery::exercise(
        &root,
        &binary,
        &path,
        port,
        [&first, &second, &third],
        if named { "audit" } else { "default" },
        command,
    );
    if matches!(run, Run::Standard) {
        cmd::exercise(&root, &binary, &path, port);
    }
}
