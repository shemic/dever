//! 登录走真实 Argon2、Model 会话和 Cookie；退出必须同时撤销业务会话。
use super::*;
mod cookie;

#[test]
fn generated_login_and_logout_keep_cookies_with_the_committed_business_result() {
    let root = project(
        "api-session",
        r#"
setting password_hash:Text
type Identity {id:Text,user_id:data.user.id?,tenant_id:data.tenant.id?}
flow verify(claims:dever.auth.Claims) (identity:Identity)
| step | kind | do |
| user | data | data.user.first(name==claims.subject) |
| - | check | user!=null else Unauthorized |
| token | calc | uuid.parse(claims.session) |
| - | check | token!=null else Unauthorized |
| session | data | data.session.first(token==token) |
| - | check | session!=null else Unauthorized |
| - | check | session.subject==claims.subject else Unauthorized |
| identity | calc | Identity {id=claims.subject,user_id=user.id,tenant_id=null} |
flow login(name:Text,password:Secret,accept:Bool) ()
| step | kind | do |
| valid | calc | blocking(dever.crypto.passwordVerify(password,password_hash)) |
| - | check | valid else Unauthorized |
| - | flow | app.openSession(name,accept) |
transaction flow openSession(subject:Text,accept:Bool) ()
| step | kind | do |
| row | data | data.session.create({subject=subject}) |
| - | calc | dever.auth.issueCookie(subject,uuid.toText(row.token),null) |
| - | check | accept else Conflict |
flow current() (out:Text)
| step | kind | do |
| out | calc | dever.auth.id() |
flow clear() ()
| step | kind | do |
| - | calc | dever.auth.clearCookie() |
flow issueToken() (out:Secret)
| step | kind | do |
| out | calc | dever.auth.issue("alice","probe",null) |
flow probe() (out:Int)
| step | kind | do |
| task | calc | run(app.issueToken()) |
| token | calc | wait(task) |
| out | calc | length(dever.crypto.hmacSha256(token,dever.bytes.fromText("probe"))) |
flow logout() ()
| step | kind | do |
| session | calc | dever.auth.session() |
| token | calc | uuid.parse(session) |
| - | check | token!=null else Unauthorized |
| - | data | data.session.delete({where=token==token}) |
| - | calc | dever.auth.clearCookie() |
flow count() (out:Int)
| step | kind | do |
| out | data | data.session.count() |
flow cookieRead() (out:Text?)
| step | kind | do |
| out | calc | dever.api.cookie("session") |
flow cookieWrite() ()
| step | kind | do |
| - | calc | dever.api.setCookie("session","forged",dever.api.secureCookieOptions()) |
"#,
        "public long post login = app.login\nauthenticated get current = app.current\nauthenticated post clear = app.clear\nauthenticated post probe = app.probe\nauthenticated post logout = app.logout\ncmd count = app.count\npublic get cookieRead=app.cookieRead\npublic post cookieWrite=app.cookieWrite",
    );
    let models = root.join("module/demo/service/data");
    fs::create_dir_all(&models).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(
        models.join("user.dever"),
        "global type User {name:Text unique}\nseed {{name=\"alice\"}}",
    )
    .unwrap();
    fs::write(
        models.join("tenant.dever"),
        "global type Tenant {name:Text}",
    )
    .unwrap();
    fs::write(
        models.join("session.dever"),
        "global type Session {token:Uuid generated unique,subject:Text}",
    )
    .unwrap();
    let (path, port, mut config) = config(&root);
    config["database"] =
        serde_json::json!({"default":{"type":"sqlite","path":"data/main.db","max_connections":1}});
    config["sites"]["front"]["auth"] = serde_json::json!("users");
    config["sites"]["front"]["origin"] = serde_json::json!("http://localhost");
    config["auth"] = serde_json::json!({"providers":{"users":{"verify":"demo.service.verify","jwtSecret":"01234567890123456789012345678901","ttlSeconds":3600,"cookie":"session"}}});
    let password =
        dever_runtime::value::secret::Secret::from_input(b"session-test-password".to_vec());
    config["module"] = serde_json::json!({"demo":{"service":{"password_hash":dever_runtime::crypto::password_hash(&password).unwrap()}}});
    fs::write(&path, config.to_string()).unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let command = |name: &str| {
        let mut cmd = Command::new(&artifact.binary);
        cmd.arg("--config").arg(&path).arg(name);
        if name != "migrate" {
            cmd.arg("{}");
        }
        success(cmd.output().unwrap())
    };
    command("migrate");
    let server = Server::start(&artifact.binary, &path, port);
    let json = "Content-Type: application/json\r\nOrigin: http://localhost\r\n";
    let body = |password: &str, accept| {
        serde_json::json!({"name":"alice","password":password,"accept":accept}).to_string()
    };
    let login = "/demo/service/front/main/login";
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/cookieRead", "", "")
            .0,
        403
    );
    assert_eq!(
        server
            .call("POST", "/demo/service/front/main/cookieWrite", "{}", json)
            .0,
        403
    );
    let failed = server.response("POST", login, &body("wrong", true), json);
    assert_eq!(failed.0, 401);
    assert!(!failed.2.contains("set-cookie"));
    let rollback = server.response("POST", login, &body("session-test-password", false), json);
    assert_eq!(rollback.0, 409);
    assert!(!rollback.2.contains("set-cookie"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&command("demo.service.count")).unwrap()["data"],
        0
    );
    assert_eq!(
        server
            .call(
                "POST",
                login,
                &body("session-test-password", true),
                "Content-Type: application/json\r\nOrigin: http://attacker.invalid\r\n"
            )
            .0,
        403
    );
    let issued = server.response("POST", login, &body("session-test-password", true), json);
    assert_eq!(issued.0, 200);
    let cookie = issued
        .2
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .expect("issued Cookie");
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    let headers = format!("Cookie: {}\r\n{json}", cookie.split(';').next().unwrap());
    assert_eq!(
        server
            .call("POST", "/demo/service/front/main/probe", "{}", &headers)
            .1["data"],
        32
    );
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/current", "", &headers)
            .1["data"],
        "alice"
    );
    let cleared = server.response("POST", "/demo/service/front/main/clear", "{}", &headers);
    assert_eq!(cleared.0, 200);
    assert!(cleared.2.contains("Max-Age=0"));
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/current", "", &headers)
            .0,
        200,
        "clearing browser Cookie must not claim server-side revocation"
    );
    let logout = server.response("POST", "/demo/service/front/main/logout", "{}", &headers);
    assert_eq!(logout.0, 200);
    assert!(logout.2.contains("Max-Age=0"));
    assert_eq!(
        server
            .call("GET", "/demo/service/front/main/current", "", &headers)
            .0,
        401
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&command("demo.service.count")).unwrap()["data"],
        0
    );
    server.stop();
}

#[test]
fn request_metadata_and_response_headers_follow_the_real_http_request() {
    let root = project(
        "api-request-context",
        r#"
flow child() (out:Text)
| step | kind | do |
| out | calc | dever.api.request.requestId() |
flow metadata(name:Text) (id:Text, nested_id:Text, method:Text, path:Text, peer:Text, header:Text?, site:Text)
| step | kind | do |
| id | calc | dever.api.request.requestId() |
| task | calc | run(child()) |
| nested_id | calc | wait(task) |
| method | calc | dever.api.request.method() |
| path | calc | dever.api.request.path() |
| peer | calc | dever.api.request.clientAddress() |
| header | calc | dever.api.request.header(name) |
| site | calc | dever.site.key() |
flow reply(accept:Bool, name:Text, value:Text) ()
| step | kind | do |
| - | calc | dever.api.request.setHeader(name,value) |
| - | check | accept else Conflict |
"#,
        "public get metadata=app.metadata\npublic post reply=app.reply",
    );
    let (path, port, mut config) = config(&root);
    let site = config["sites"]
        .as_object_mut()
        .unwrap()
        .remove("front")
        .unwrap();
    config["sites"]["trusted_front"] = site;
    fs::write(&path, config.to_string()).unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let server = Server::start(&artifact.binary, &path, port);
    let route = "/demo/service/front/main/metadata";
    let (status, value) = server.call(
        "GET",
        &format!("{route}?name=x-label"),
        "",
        "X-Label: value\r\nX-Forwarded-For: 203.0.113.1\r\n",
    );
    assert_eq!(status, 200, "{value}");
    let data = &value["data"];
    assert_eq!(data["id"], data["nested_id"]);
    let first_id = data["id"].as_str().unwrap();
    // UUID 形式也排除了即使在本测试 PID 不同的情况下仍会通过的旧格式。
    assert!(dever_runtime::value::uuid::Uuid::parse(first_id).is_some());
    assert_eq!(first_id.as_bytes()[14], b'4');
    assert_eq!(data["method"], "GET");
    assert_eq!(data["path"], route);
    assert_eq!(data["peer"], "127.0.0.1");
    assert_eq!(data["header"], "value");
    assert_eq!(data["site"], "trusted_front");
    let (status, next) = server.call("GET", &format!("{route}?name=x-label"), "", "");
    assert_eq!(status, 200);
    assert_ne!(next["data"]["id"], data["id"]);
    assert!(next["data"]["header"].is_null());

    let (_, replica_port, _) = super::config(&root);
    config["http"]["port"] = serde_json::json!(replica_port);
    let replica_path = path.with_file_name("replica.json");
    fs::write(&replica_path, config.to_string()).unwrap();
    let replica = Server::start(&artifact.binary, &replica_path, replica_port);
    let (status, response) = replica.call("GET", &format!("{route}?name=x-label"), "", "");
    assert_eq!(status, 200, "{response}");
    let replica_data = &response["data"];
    assert_eq!(replica_data["id"], replica_data["nested_id"]);
    let replica_id = replica_data["id"].as_str().unwrap();
    assert!(dever_runtime::value::uuid::Uuid::parse(replica_id).is_some());
    assert_eq!(replica_id.as_bytes()[14], b'4');
    assert_ne!(replica_id, first_id);
    assert_ne!(replica_data["id"], next["data"]["id"]);
    replica.stop();
    for name in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
        "x-api-key",
    ] {
        assert_eq!(
            server
                .call("GET", &format!("{route}?name={name}"), "", "")
                .0,
            403
        );
    }
    let reply = "/demo/service/front/main/reply";
    let call = |accept, name: &str, value: &str| {
        server.response(
            "POST",
            reply,
            &serde_json::json!({"accept":accept,"name":name,"value":value}).to_string(),
            "Content-Type: application/json\r\n",
        )
    };
    let (status, _, headers) = call(true, "X-Result", "saved");
    assert_eq!(status, 200);
    assert!(headers.to_ascii_lowercase().contains("x-result: saved"));
    let (status, _, headers) = call(false, "X-Result", "discarded");
    assert_eq!(status, 409);
    assert!(!headers.to_ascii_lowercase().contains("x-result:"));
    for name in [
        "Content-Type",
        "Set-Cookie",
        "Content-Length",
        "Connection",
        "Transfer-Encoding",
        "Upgrade",
        "Host",
        "TE",
    ] {
        assert_eq!(call(true, name, "x").0, 403, "{name}");
    }
    assert_eq!(call(true, "X-Result", "bad\r\nInjected: value").0, 400);
    assert_eq!(call(true, "X-Result", &"x".repeat(70000)).0, 400);
    server.stop();
}

#[test]
fn request_context_cannot_escape_to_commands_jobs_or_model_writes() {
    let root = project(
        "api-request-boundary",
        "flow read() (out:Text)\n| step | kind | do |\n| out | calc | dever.api.request.path() |",
        "cmd read=app.read",
    );
    let loaded = Project::load(&root).unwrap();
    assert!(
        program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap()
            .message
            .contains("request context")
    );
    fs::write(
        root.join("module/demo/service/api/front/main.dever"),
        "job read() retry(1) timeout(1000)=app.read",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert!(
        program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap()
            .message
            .contains("request context")
    );
    fs::write(root.join("module/demo/service/api/front/main.dever"), "").unwrap();
    write_source(
        root.join("module/demo/service/app/main.dever"),
        "flow read() (out:Text)\n| step | kind | do |\n| out | calc | dever.site.key() |",
    )
    .unwrap();
    for binding in [
        "cmd read=app.read",
        "job read() retry(1) timeout(1000)=app.read",
    ] {
        fs::write(
            root.join("module/demo/service/api/front/main.dever"),
            binding,
        )
        .unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(
            program::check(&loaded.declarations, &loaded.modules)
                .err()
                .unwrap()
                .message
                .contains("request context")
        );
    }
    fs::write(root.join("module/demo/service/api/front/main.dever"), "").unwrap();
    write_source(
        root.join("module/demo/service/data/main.dever"),
        "type Service {private origin:Text create = dever.api.request.path()}",
    )
    .unwrap();
    analyze(&root);
    write_source(
        root.join("module/demo/service/data/main.dever"),
        "type Service {private origin:Text create = dever.api.request.setHeader(\"x\",\"y\")}",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    assert!(program::check(&loaded.declarations, &loaded.modules).is_err());
}
