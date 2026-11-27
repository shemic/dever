use super::*;

#[test]
fn related_records_load_in_batches_on_one_sqlite_connection() {
    exercise(
        "model-relations",
        serde_json::json!({"type":"sqlite","path":"data/main.db","max_connections":1,"max_page_size":2}),
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_related_records_load_in_batches() {
    exercise(
        "model-relations-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":1,"max_page_size":2}),
    );
}

fn exercise(name: &str, mut database: serde_json::Value) {
    let root = directory(name);
    let domain = root.join("module/demo/people");
    fs::create_dir_all(domain.join("data")).unwrap();
    for (name, source) in [
        (
            "organization",
            "type Organization {name:Text unique}\nseed {{name=\"Team\"}}",
        ),
        (
            "user",
            "type User {name:Text unique,organization_id:data.organization.id?,manager_id:data.user.id?,extra:Json default \"{\\\"x\\\":1}\"}\nrelation posts = data.post.author_id\nseed {{name=\"Ada\",organization_id=1,manager_id=null},{name=\"Ben\",organization_id=null,manager_id=1}}",
        ),
        (
            "post",
            "type Post {title:Text unique,author_id:data.user.id}\nseed {{title=\"first\",author_id=1},{title=\"second\",author_id=1},{title=\"third\",author_id=2}}",
        ),
    ] {
        fs::write(domain.join(format!("data/{name}.dever")), source).unwrap();
    }
    write_source(domain.join("app/main.dever"), r#"
rule orgName(value:data.organization.Organization?) (out:Text)
| value | out |
| null | "none" |
| other | value.name |
rule organization(value:Related<data.organization.Organization?>) (out:Text)
| value | out |
| Unloaded | "unloaded" |
| Loaded(row) | orgName(row) |
rule posts(value:Related<List<data.post.Post>>) (out:Int)
| value | out |
| Unloaded | -1 |
| Loaded(rows) | length(rows) |
rule takePosts(value:Related<List<data.post.Post>>) (out:List<data.post.Post>)
| value | out |
| Unloaded | [] |
| Loaded(rows) | rows |
loop titles(rows:List<data.post.Post>) (out:List<Text>)
| each row in rows | result |
| out | list row.title |
rule managerName(value:Related<data.user.User?>) (out:Text)
| value | out |
| Unloaded | "unloaded" |
| Loaded(row) | optionalUser(row) |
rule optionalUser(value:data.user.User?) (out:Text)
| value | out |
| null | "none" |
| other | value.name+":"+organization(value.organization) |
flow owned() (names:List<Text>, copies:List<Text>, manager:Text)
| step | kind | do |
| first | data | data.user.get(name=="Ada", with = [posts]) |
| last | data | data.user.first(name=="Ben", with = [manager]) |
| - | check | last != null else NotFound |
| names | loop | titles(takePosts(first.posts)) |
| copies | loop | titles(takePosts(first.posts)) |
| manager | rule | managerName(last.manager) |
show(value:data.user.User) (out:Text) {out=value.name+":"+organization(value.organization)+":"+int.toText(posts(value.posts))}
loop labels(rows:List<data.user.User>) (out:List<Text>)
| each row in rows | result |
| out | list show(row) |
flow plain() (out:List<Text>)
| step | kind | do |
| page | data | data.user.page(order = id.asc, size = 2) |
| out | loop | labels(page.items) |
flow users() (out:List<Text>)
| step | kind | do |
| rows | data | data.user.page(order = id.asc, size = 2, with = [organization,manager,posts]).items |
| out | loop | labels(rows) |
flow first() (out:Text)
| step | kind | do |
| user | data | data.user.first(order = id.asc, with = [organization,posts]) |
| - | check | user != null else NotFound |
| out | calc | show(user) |
flow cursor() (out:List<Text>)
| step | kind | do |
| first | data | data.user.cursor(order = id.asc, size = 1, with = [organization,posts]) |
| next | data | data.user.cursor(order = id.asc, size = 1, after = first.next, with = [organization,posts]) |
| out | loop | labels(next.items) |
flow empty() (out:List<Text>)
| step | kind | do |
| page | data | data.user.page(name=="missing", size = 2, with = [organization,posts]) |
| out | loop | labels(page.items) |
echo(value:data.user.User) (out:data.user.User) {out=value}
decoded(value:data.user.User) (out:Text) {out=show(value)}
flow plainRows() (out:data.user.Page)
| step | kind | do |
| out | data | data.user.page(order = id.asc, size = 2) |
flow loadedRows() (out:data.user.Page)
| step | kind | do |
| out | data | data.user.page(order = id.asc, size = 2, with = [organization,manager,posts]) |
flow post() (out:data.post.Post?)
| step | kind | do |
| out | data | data.post.first(title=="first", with = [author]) |
"#).unwrap();
    fs::write(domain.join("api.dever"), "cmd plain=app.plain\ncmd users=app.users\ncmd first=app.first\ncmd cursor=app.cursor\ncmd empty=app.empty\ncmd owned=app.owned\ncmd echo=app.echo\ncmd decoded=app.decoded\ncmd plainRows=app.plainRows\ncmd loadedRows=app.loadedRows\ncmd post=app.post").unwrap();
    fs::create_dir_all(domain.join("api/front")).unwrap();
    fs::write(domain.join("api/front/wire.dever"), "public post echo=app.echo\npublic get plainRows=app.plainRows\npublic get loadedRows=app.loadedRows\npublic get post=app.post").unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let (config, port, mut settings) = crate::api::config(&root);
    settings["database"] = serde_json::json!({"default":database});
    fs::write(&config, settings.to_string()).unwrap();
    let (project, program) = analyze(&root);
    let binary = build::build(&project, &program, "main", Profile::Dev, None).unwrap();
    success(
        Command::new(&binary.binary)
            .args(["--config", config.to_str().unwrap(), "migrate"])
            .output()
            .unwrap(),
    );
    let call = |name: &str| {
        Command::new(&binary.binary)
            .args([
                "--config",
                config.to_str().unwrap(),
                &format!("demo.people.{name}"),
                "{}",
            ])
            .output()
            .unwrap()
    };
    let data = |name: &str| {
        serde_json::from_str::<serde_json::Value>(&success(call(name))).unwrap()["data"].clone()
    };
    assert_eq!(
        data("plain"),
        serde_json::json!(["Ada:unloaded:-1", "Ben:unloaded:-1"])
    );
    assert_eq!(
        data("users"),
        serde_json::json!(["Ada:Team:2", "Ben:none:1"])
    );
    assert_eq!(data("first"), "Ada:Team:2");
    assert_eq!(data("cursor"), serde_json::json!(["Ben:none:1"]));
    assert_eq!(data("empty"), serde_json::json!([]));
    assert_eq!(
        data("owned"),
        serde_json::json!({"names":["second","first"],"copies":["second","first"],"manager":"Ada:unloaded"})
    );
    wire_contract(&binary.binary, &config, port, data);
    database["max_page_size"] = 1.into();
    fs::write(
        &config,
        serde_json::json!({"database":{"default":database}}).to_string(),
    )
    .unwrap();
    assert!(!call("first").status.success());
}

fn wire_contract(
    binary: &Path,
    config: &Path,
    port: u16,
    data: impl Fn(&str) -> serde_json::Value,
) {
    let page = data("plainRows");
    assert_eq!(page, data("loadedRows"));
    let user = &page["items"][0];
    let keys = user
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "created_at",
            "extra",
            "id",
            "manager_id",
            "name",
            "organization_id"
        ]
    );
    assert_eq!(user["extra"], serde_json::json!({"x":1}));
    assert!(page["items"][1]["organization_id"].is_null());
    let input = serde_json::json!({"value":user});
    let echo = |name: &str, value: &serde_json::Value| {
        Command::new(binary)
            .args([
                "--config",
                config.to_str().unwrap(),
                &format!("demo.people.{name}"),
                &value.to_string(),
            ])
            .output()
            .unwrap()
    };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&success(echo("echo", &input))).unwrap()["data"],
        *user
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&success(echo("decoded", &input))).unwrap()["data"],
        "Ada:unloaded:-1"
    );
    let server = crate::api::Server::start(binary, config, port);
    for name in ["plainRows", "loadedRows", "post"] {
        let (status, reply) =
            server.call("GET", &format!("/demo/people/front/wire/{name}"), "", "");
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["data"], data(name));
    }
    let (status, reply) = server.call(
        "POST",
        "/demo/people/front/wire/echo",
        &input.to_string(),
        "Content-Type: application/json\r\n",
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["data"], *user);
    for relation in ["organization", "manager", "posts"] {
        for state in [
            serde_json::json!("Unloaded"),
            serde_json::json!({"Loaded":null}),
        ] {
            let mut input = input.clone();
            input["value"][relation] = state;
            assert!(!echo("echo", &input).status.success());
            assert_eq!(
                server
                    .call(
                        "POST",
                        "/demo/people/front/wire/echo",
                        &input.to_string(),
                        "Content-Type: application/json\r\n"
                    )
                    .0,
                400
            );
        }
    }
    server.stop();
}

#[test]
fn relation_contract_rejects_invalid_declarations_queries_and_explicit_wire_relations() {
    let root = project(
        "model-relation-contract",
        "flow read() (out:Int)\n| step | kind | do |\n| out | data | data.count() |",
    );
    let article = root.join("module/demo/article/data/main.dever");
    let user = root.join("module/demo/user/data/main.dever");
    let app = root.join("module/demo/article/app/main.dever");
    let base = "type Article {title:Text, author_id:demo.user.data.id}";
    write_source(&article, base).unwrap();
    for query in [
        "data.page(with = [unknown])",
        "data.page(with = [author,author])",
        "data.page(with = [author.name])",
        "data.page(with = author)",
        "data.count(with = [author])",
        "data.list(page = 1)",
        "data.page(limit = 3)",
        "data.list(limit = 1, limit = 2)",
        "data.get()",
        "data.get(order = id.asc)",
        "data.get(with = [author])",
        "data.create({title=\"x\",author_id=1,author=Unloaded})",
    ] {
        write_source(
            &app,
            format!("flow read() ()\n| step | kind | do |\n| - | data | {query} |"),
        )
        .unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(
            program::check(&loaded.declarations, &loaded.modules).is_err(),
            "accepted {query}"
        );
    }
    write_source(
        &app,
        "flow read() (out:data.Article?)\n| step | kind | do |\n| out | data | data.first() |",
    )
    .unwrap();
    for model in [
        "type Article {title:Text,author:Text,author_id:demo.user.data.id}",
        "type Article {title:Text}\nrelation users = demo.user.data.name",
        "type Article {title:Text}\nrelation users = demo.user.data.missing",
    ] {
        write_source(&article, model).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty());
        assert!(
            program::check(&loaded.declarations, &loaded.modules).is_err(),
            "accepted {model}"
        );
    }
    write_source(&article, base).unwrap();
    write_source(&user, "database archive\ntype User {name:Text}").unwrap();
    let loaded = Project::load(&root).unwrap();
    assert!(program::check(&loaded.declarations, &loaded.modules).is_err());
    write_source(&user, "type User {name:Text}").unwrap();
    write_source(
        &app,
        "echo(value:Related<demo.user.data.User>) (out:Related<demo.user.data.User>) {out=value}",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd echo=app.echo",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    let error = program::check(&loaded.declarations, &loaded.modules)
        .err()
        .unwrap();
    assert!(error.message.contains("relation"), "{error:?}");
}
