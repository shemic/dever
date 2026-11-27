use super::*;

#[test]
fn model_streams_propagate_driver_errors_and_consume_rows_in_loops() {
    exercise(
        "model-stream",
        serde_json::json!({"type":"sqlite","path":"data/model.db","max_connections":1}),
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_model_streams() {
    exercise(
        "model-stream-postgres",
        serde_json::json!({"type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),"tls":"disabled","max_connections":1}),
    );
}

fn exercise(name: &str, database: serde_json::Value) {
    let app = r#"
flow rows(keyword: Text) (out: AsyncStream<data.Article>)
| step | kind | do |
| out | data | data.stream(title.contains(keyword), order = id.asc) |
loop titles(rows: AsyncStream<data.Article>) (out: List<Text>)
| each row in rows | result |
| out | list row.title |
loop first(rows: AsyncStream<data.Article>) (out: Text?)
| each row in rows | result |
| out | first row.title |
loop parallelTitles(rows: AsyncStream<data.Article>) (out: List<Text>)
| each row in rows parallel(2) | result |
| out | list row.title |
flow list(keyword: Text) (out: List<Text>)
| step | kind | do |
| rows | flow | rows(keyword) |
| out | loop | titles(rows) |
flow parallelList(keyword: Text) (out: List<Text>)
| step | kind | do |
| rows | flow | rows(keyword) |
| out | loop | parallelTitles(rows) |
flow firstThenCount(keyword: Text) (first: Text?, count: Int)
| step | kind | do |
| rows | flow | rows(keyword) |
| first | loop | first(rows) |
| count | data | data.count() |
flow fromList(value: data.Article) (out: List<Text>)
| step | kind | do |
| rows | calc | stream([value]) |
| out | loop | titles(rows) |
"#;
    let root = project(name, app);
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article {title:Text unique}\nseed {{title=\"first\"},{title=\"second\"},{title=\"third\"}}",
    )
    .unwrap();
    fs::write(root.join("module/demo/article/api.dever"), "cmd list = app.list\ncmd parallelList = app.parallelList\ncmd firstThenCount = app.firstThenCount\ncmd fromList = app.fromList").unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        serde_json::json!({"database":{"default":database}}).to_string(),
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let call = |name: &str, input: &str| {
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .args([name, input])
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
    for entry in ["list", "parallelList"] {
        let response: serde_json::Value = serde_json::from_str(&success(call(
            &format!("demo.article.{entry}"),
            r#"{"keyword":""}"#,
        )))
        .unwrap();
        assert_eq!(
            response["data"],
            serde_json::json!(["first", "second", "third"])
        );
    }
    let response: serde_json::Value = serde_json::from_str(&success(call(
        "demo.article.firstThenCount",
        r#"{"keyword":""}"#,
    )))
    .unwrap();
    assert_eq!(
        response["data"],
        serde_json::json!({"first":"first","count":3})
    );
    let response: serde_json::Value = serde_json::from_str(&success(call(
        "demo.article.list",
        r#"{"keyword":"missing"}"#,
    )))
    .unwrap();
    assert_eq!(response["data"], serde_json::json!([]));
    let response: serde_json::Value = serde_json::from_str(&success(call(
        "demo.article.fromList",
        r#"{"value":{"id":1,"created_at":"2026-11-12T00:00:00Z","title":"local"}}"#,
    )))
    .unwrap();
    assert_eq!(response["data"], serde_json::json!(["local"]));
}

#[test]
fn stream_creation_and_consumption_are_rejected_in_transaction_flows() {
    let root = project(
        "model-stream-transaction",
        "transaction flow rows() (out: AsyncStream<data.Article>)\n| step | kind | do |\n| out | data | data.stream() |",
    );
    let project = Project::load(&root).unwrap();
    let error = program::check(&project.declarations, &project.modules)
        .err()
        .unwrap();
    assert_eq!(error.code, "C013");
}
