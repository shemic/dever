//! 真实 REST 请求验证声明式 CRUD、字段边界和不可绕过的对象归属。
use super::*;

#[test]
fn generated_rest_uses_model_contracts_and_sql_owner_filters() {
    exercise(
        "rest",
        serde_json::json!({"type":"sqlite","path":"data/main.db","max_connections":1,"max_page_size":5}),
    );
}
#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_generated_rest_uses_model_contracts_and_sql_owner_filters() {
    exercise(
        "rest-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":1,"max_page_size":5}),
    );
}
fn exercise(name: &str, database: serde_json::Value) {
    let root = project(
        name,
        r#"
type Identity {id:Text,user_id:data.user.id?,tenant_id:data.tenant.id?}
apply(callback:handler(value:Text) (out:Text),input:Text) (output:Text) {output=callback(input)}
flow verify(claims:dever.auth.Claims) (identity:Identity)
| step | kind | do |
| user | data | data.user.first(name == claims.subject) |
| - | check | user != null else Unauthorized |
| identity | calc | Identity {id=claims.subject,user_id=user.id,tenant_id=null} |
"#,
        "rest data.article",
    );
    let models = root.join("module/demo/service/data");
    fs::create_dir_all(&models).unwrap();
    fs::write(
        models.join("user.dever"),
        "global type User {name:Text unique}\nseed {{name=\"alice\"},{name=\"bob\"}}",
    )
    .unwrap();
    fs::write(
        models.join("tenant.dever"),
        "global type Tenant {name:Text}",
    )
    .unwrap();
    fs::write(
        models.join("article.dever"),
        r#"
type State {Draft,Published}
type Article {
 private owner user_id: data.user.id = dever.auth.userId()
 title:Text(1,80) unique create = domain.normalize(input) replace = text.lower(input) search = domain.normalize(input)
 body:Json? default "{\"source\":\"default\"}"
 score:Int >= 0 default 7
 state:State default Draft
 tag:Text? default "automatic"
 uid:Uuid generated
 private secret:Text create = "hidden" replace = "changed"
 private creation_key:Text unique create = dever.auth.id()
 source:Text create = "created" replace = "replaced"
 request_method:Text create = dever.api.request.method() replace = dever.api.request.method()
 request_path:Text create = dever.api.request.path() replace = dever.api.request.path()
 request_label:Text? create = dever.api.request.header("x-label") replace = dever.api.request.header("x-label")
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("module/demo/service/domain.dever"),
        "normalize(input:Text) (value:Text) {value=text.trim(input)}",
    )
    .unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let (path, port, mut config) = config(&root);
    config["database"] = serde_json::json!({"default":database});
    config["sites"]["front"]["auth"] = serde_json::json!("users");
    config["sites"]["front"]["origin"] = serde_json::json!("http://localhost");
    config["auth"] = serde_json::json!({"providers":{"users":{"verify":"demo.service.verify","jwtSecret":"01234567890123456789012345678901","ttlSeconds":3600,"cookie":"session"}}});
    fs::write(&path, config.to_string()).unwrap();
    let (loaded, program) = analyze(&root);
    let index = dever::compiler::inspect::analyze(&loaded, None, 2, true).unwrap();
    assert!(index.diagnostics.is_empty());
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    success(
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&path)
            .arg("migrate")
            .output()
            .unwrap(),
    );
    for user in [1, 2] {
        success(
            Command::new(&artifact.binary)
                .arg("--config")
                .arg(&path)
                .arg("dever.auth.owner")
                .arg(serde_json::json!({"site":"front","user_id":user,"tenant":null}).to_string())
                .output()
                .unwrap(),
        );
    }
    let provider = dever_runtime::auth::Provider::new(
        "users".into(),
        dever_runtime::value::secret::Secret::from_input(
            b"01234567890123456789012345678901".to_vec(),
        ),
        3600,
    )
    .unwrap();
    let headers = |subject: &str| {
        let header =
            dever_runtime::auth::request::Cookie::new("session".into(), "http://localhost")
                .unwrap()
                .issue(
                    &provider,
                    &dever_runtime::auth::Claims {
                        subject: subject.into(),
                        session: "session".into(),
                        tenant: None,
                        site: "front".into(),
                    },
                    dever_runtime::value::calendar::DateTime::now()
                        .unwrap()
                        .millis()
                        / 1000,
                )
                .unwrap();
        format!(
            "Cookie: {}\r\nOrigin: http://localhost\r\nContent-Type: application/json\r\n",
            std::str::from_utf8(&header.value)
                .unwrap()
                .split(';')
                .next()
                .unwrap()
        )
    };
    let alice = headers("alice");
    let bob = headers("bob");
    let server = Server::start(&artifact.binary, &path, port);
    let route = "/demo/service/front/main";
    assert_eq!(server.call("GET", route, "", "").0, 401);
    let (status, body) = server.call("POST", route, r#"{"title":" 中文 "}"#, &alice);
    assert_eq!(status, 200, "{body}");
    let created = &body["data"];
    assert_eq!(created["title"], "中文");
    assert_eq!(created["score"], 7);
    assert_eq!(created["body"], serde_json::json!({"source":"default"}));
    assert_eq!(created["state"], "Draft");
    assert_eq!(created["tag"], "automatic");
    assert_eq!(created["source"], "created");
    assert_eq!(created["request_method"], "POST");
    assert_eq!(created["request_path"], route);
    assert!(created["request_label"].is_null());
    assert!(created.get("secret").is_none());
    assert!(created.get("user_id").is_none());
    assert_eq!(created["uid"].as_str().unwrap().len(), 36);
    let detail = format!("{route}/{}", created["id"]);
    assert_eq!(server.call("GET", &detail, "", &alice).1["data"], *created);
    for (method, body) in [
        ("GET", ""),
        ("PUT", r#"{"title":"stolen"}"#),
        ("DELETE", ""),
    ] {
        assert_eq!(server.call(method, &detail, body, &bob).0, 404);
    }
    assert_eq!(server.call("GET", route, "", &bob).1["data"]["total"], 0);
    let page = server.call("GET", route, "", &alice).1;
    assert_eq!(page["data"]["size"], 5);
    assert_eq!(page["data"]["total"], 1);
    assert_eq!(
        server
            .call(
                "GET",
                &format!("{route}?title=%20%E4%B8%AD%E6%96%87%20"),
                "",
                &alice
            )
            .1["data"]["total"],
        1
    );
    assert_eq!(
        server
            .call("GET", &format!("{route}?title=absent"), "", &alice)
            .1["data"]["total"],
        0
    );
    assert_eq!(
        server
            .call(
                "GET",
                &format!("{route}?title=%E4%B8%AD%E6%96%87"),
                "",
                &bob
            )
            .1["data"]["total"],
        0
    );
    for body in [
        r#"{"title":" "}"#,
        r#"{"title":"one","title":"two"}"#,
        r#"{"title":"bad","score":null}"#,
        r#"{"title":"bad","score":-1}"#,
        r#"{"title":"bad","user_id":2}"#,
        r#"{"title":"bad","secret":"forged"}"#,
        r#"{"title":"bad","request_method":"forged"}"#,
        r#"{"title":"bad","uid":"forged"}"#,
        r#"{"title":"bad","state":"Missing"}"#,
    ] {
        assert_eq!(server.call("POST", route, body, &alice).0, 400, "{body}");
    }
    assert_eq!(
        server.call("POST", route, r#"{"title":"中文"}"#, &alice).0,
        409
    );
    for suffix in ["?extra=1", "?page=0", "?size=6", "?page=1&page=2"] {
        assert_eq!(
            server
                .call("GET", &format!("{route}{suffix}"), "", &alice)
                .0,
            400
        );
    }
    let (status, _, head) = server.response("PUT", route, "{}", &alice);
    assert_eq!(status, 405);
    assert!(head.to_ascii_lowercase().contains("allow: get, post"));
    assert_eq!(
        server
            .call("POST", &format!("{route}/invalid"), "{}", &alice)
            .0,
        404
    );
    assert_eq!(
        server
            .call("GET", &format!("{detail}?extra=1"), "", &alice)
            .0,
        400
    );
    let (status, replaced) = server.call(
        "PUT",
        &detail,
        r#"{"title":"new","tag":null,"body":{"value":0.12345678901234567890123456789}}"#,
        &alice,
    );
    assert_eq!(status, 200, "{replaced}");
    assert_eq!(replaced["data"]["source"], "replaced");
    assert_eq!(
        server
            .call("POST", route, r#"{"title":"different"}"#, &alice)
            .0,
        409
    );
    assert!(replaced["data"]["tag"].is_null());
    assert_eq!(replaced["data"]["uid"], created["uid"]);
    assert_eq!(server.call("GET", &detail, "", &alice).1, replaced);
    assert_eq!(server.call("DELETE", &detail, "", &alice).0, 200);
    assert_eq!(server.call("DELETE", &detail, "", &alice).0, 404);
    assert_eq!(server.call("GET", route, "", &alice).1["data"]["total"], 0);
    server.stop();
}
