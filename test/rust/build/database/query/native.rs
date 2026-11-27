use super::*;

#[test]
fn named_sql_runs_typed_queries_and_keeps_real_result_failures() {
    let root = project(
        "named-sql-native",
        r#"
type Title { title: Text }
flow lookup(title: Text) (out: Title?)
| step | kind | do |
| out | data | data.lookup(title) |
flow titles(limit: Int >= 1 and <= 10) (out: List<Title>)
| step | kind | do |
| out | data | data.titles(limit) |
flow full() (out: data.Article)
| step | kind | do |
| out | data | data.full() |
flow invalid() (out: Title)
| step | kind | do |
| out | data | data.invalid() |
flow duplicate() (out: Title?)
| step | kind | do |
| out | data | data.duplicate() |
flow invalidId() (out: data.Article)
| step | kind | do |
| out | data | data.invalidId() |
"#,
    );
    write_source(
        root.join("module/demo/article/data/main.dever"),
        r#"
type Article { title: Text(2,80) unique }
seed { {title = "hello"}, {title = "雪' OR 1=1 --"} }
sql lookup(title: Text) (row: app.Title?) {
    sqlite = "SELECT title FROM demo_article WHERE title=?1"
    postgres = "SELECT title FROM demo_article WHERE title=$1"
}
sql titles(limit: Int >= 1 and <= 10) (rows: List<app.Title>) {
    sqlite = "SELECT title FROM demo_article ORDER BY id LIMIT ?1"
    postgres = "SELECT title FROM demo_article ORDER BY id LIMIT $1"
}
sql full() (row: Article) {
    sqlite = "SELECT id,created_at,title FROM demo_article WHERE id=1"
    postgres = "SELECT id,created_at,title FROM demo_article WHERE id=1"
}
sql invalid() (row: app.Title) {
    sqlite = "SELECT 3 AS title"
    postgres = "SELECT 3::BIGINT AS title"
}
sql duplicate() (row: app.Title?) {
    sqlite = "SELECT title FROM demo_article"
    postgres = "SELECT title FROM demo_article"
}
sql invalidId() (row: Article) {
    sqlite = "SELECT 0 AS id, created_at, title FROM demo_article WHERE id=1"
    postgres = "SELECT 0::BIGINT AS id, created_at, title FROM demo_article WHERE id=1"
}
"#,
    )
    .unwrap();
    fs::write(root.join("module/demo/article/api.dever"), "cmd lookup = app.lookup\ncmd titles = app.titles\ncmd full = app.full\ncmd invalid = app.invalid\ncmd duplicate = app.duplicate\ncmd invalidId = app.invalidId").unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        r#"{"database":{"default":{"type":"sqlite","path":"data/model.db","max_page_size":2}}}"#,
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let index = dever::compiler::inspect::analyze(&loaded, None, 0, true).unwrap();
    let query = index
        .symbols
        .iter()
        .find(|s| s.name == "demo.article.data.lookup")
        .unwrap();
    assert_eq!(query.kind, "sql");
    assert!(
        index
            .calls
            .iter()
            .any(|edge| edge.callee == query.id && edge.kind == "sql")
    );
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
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
    let value = |name: &str, input: serde_json::Value| {
        serde_json::from_str::<serde_json::Value>(&success(call(name, input))).unwrap()["data"]
            .clone()
    };
    assert_eq!(
        value(
            "demo.article.lookup",
            serde_json::json!({"title":"雪' OR 1=1 --"})
        )["title"],
        "雪' OR 1=1 --"
    );
    assert!(value("demo.article.lookup", serde_json::json!({"title":"absent"})).is_null());
    assert_eq!(
        value("demo.article.titles", serde_json::json!({"limit":2}))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(value("demo.article.full", serde_json::json!({}))["id"], 1);
    for name in [
        "demo.article.invalid",
        "demo.article.duplicate",
        "demo.article.invalidId",
    ] {
        assert!(
            !call(name, serde_json::json!({})).status.success(),
            "{name}"
        );
    }
}

#[test]
fn named_sql_checks_contracts_and_only_proves_direct_reads() {
    let root = project(
        "named-sql-contract",
        "type Title { title: Text }\nflow find() (out: List<Title>)\n| step | kind | do |\n| out | data | data.find() |\n",
    );
    let path = root.join("module/demo/article/data/main.dever");
    let source = |sql: &str| {
        format!(
            "type Article {{ title: Text }}\nsql find() (rows: List<app.Title>) {{ sqlite = {}, postgres = {} }}",
            serde_json::to_string(sql).unwrap(),
            serde_json::to_string(sql).unwrap()
        )
    };
    for name in ["notifyChange", "waitChange"] {
        write_source(
            &path,
            source("SELECT title FROM demo_article").replace("sql find", &format!("sql {name}")),
        )
        .unwrap();
        let loaded = Project::load(&root).unwrap();
        let error = program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap();
        assert!(
            error.message.contains("reserved Model SQL operation"),
            "{error:?}"
        );
    }
    for (sql, readonly) in [
        ("SELECT title FROM demo_article WHERE title='?1'", true),
        ("SELECT upper(title) AS title FROM demo_article", false),
        (
            "SELECT a.title FROM demo_article AS a JOIN demo_user AS u ON u.id=a.id",
            false,
        ),
        (
            "WITH titles AS (SELECT title FROM demo_article) SELECT title FROM titles",
            false,
        ),
    ] {
        write_source(&path, source(sql)).unwrap();
        let (_, program) = analyze(&root);
        let function = program
            .functions
            .iter()
            .find(|f| f.signature.name == "demo.article.app.find")
            .unwrap();
        assert_eq!(!function.effects.database_write, readonly, "{sql}");
    }
    for sql in [
        "SELECT * FROM _dever_history",
        "SELECT title FROM demo_article; SELECT 1",
        "DELETE FROM demo_article",
    ] {
        write_source(&path, source(sql)).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(
            program::check(&loaded.declarations, &loaded.modules).is_err(),
            "{sql}"
        );
    }
    write_source(
        root.join("module/demo/user/data/main.dever"),
        "database archive\ntype User { name: Text }",
    )
    .unwrap();
    write_source(
        &path,
        source("SELECT a.title FROM demo_article AS a JOIN demo_user AS u ON a.id=u.id"),
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    assert!(
        program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap()
            .message
            .contains("database bindings")
    );
    write_source(
        &path,
        source("SELECT title FROM demo_article").replace("List<app.Title>", "Text"),
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    assert!(program::check(&loaded.declarations, &loaded.modules).is_err());
}
