use super::*;

#[test]
fn model_crud_and_transaction_use_real_database() {
    let root = project(
        "model-crud-native",
        r#"
flow create(title: Text) (out: data.Article)
| step | kind | do |
| out | data | data.create({ title = title, with = title }) |

flow read(article_id: data.id) (out: data.Article)
| step | kind | do |
| out | data | data.get(article_id) |

transaction flow rename(article_id: data.id, title: Text) (changed: Int)
| step | kind | do |
| changed | data | data.update({ where = id == article_id }, { title = title }) |

flow reject(title: Text, accepted: Bool) ()
| step | kind | do |
| saved | data | data.create({ title = title }) |
| - | check | accepted else Conflict |

flow list(page: Int, size: Int) (out: data.Page)
| step | kind | do |
| out | data | data.page(page = page, size = size, order = id.asc) |

flow items(page: Int, size: Int) (out: List<data.Article>) {
  out = data.page(title.contains("标题"), page = page, size = size, order = id.asc).items
}

flow count() (out: Int)
| step | kind | do |
| out | data | data.count() |

flow remove(article_id: data.id) (out: Int)
| step | kind | do |
| out | data | data.delete(article_id) |
"#,
    );
    write_source(root.join("module/demo/article/data/main.dever"), "type Status { Draft, Published }\ntype Article { title: Text(1, 120) unique, status: Status default Draft index, body: Text? raw, with: Text? }").unwrap();
    fs::write(root.join("module/demo/article/api.dever"),"cmd create = app.create\ncmd read = app.read\ncmd rename = app.rename\ncmd reject = app.reject\ncmd count = app.count\ncmd list = app.list\ncmd items = app.items\ncmd remove = app.remove").unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        r#"{"database":{"default":{"type":"sqlite","path":"data/model.db"}}}"#,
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
    assert!(!call("demo.article.count", "{}").status.success());
    assert!(!root.join("data/model.db").exists());
    success(
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .arg("migrate")
            .output()
            .unwrap(),
    );
    let output = success(call("demo.article.create", r#"{"title":"' OR 1=1 --"}"#));
    let saved: serde_json::Value = serde_json::from_str(&output).unwrap();
    let id = saved["data"]["id"].as_i64().unwrap();
    assert_eq!(saved["data"]["title"], "' OR 1=1 --");
    assert_eq!(saved["data"]["with"], saved["data"]["title"]);
    assert_eq!(saved["data"]["status"], "Draft");
    assert_eq!(saved["data"]["body"], serde_json::Value::Null);
    let duplicate = call("demo.article.create", r#"{"title":"' OR 1=1 --"}"#);
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("Constraint"));
    assert!(
        !call("demo.article.create", r#"{"title":"    "}"#)
            .status
            .success()
    );
    let input = serde_json::json!({"article_id":id}).to_string();
    let read: serde_json::Value =
        serde_json::from_str(&success(call("demo.article.read", &input))).unwrap();
    assert_eq!(read["data"], saved["data"]);
    success(call(
        "demo.article.rename",
        &serde_json::json!({"article_id":id,"title":"   新标题   "}).to_string(),
    ));
    let output = call(
        "demo.article.reject",
        r#"{"title":"必须回滚","accepted":false}"#,
    );
    assert!(!output.status.success());
    let count: serde_json::Value =
        serde_json::from_str(&success(call("demo.article.count", "{}"))).unwrap();
    assert_eq!(count["data"], 1);
    let page: serde_json::Value = serde_json::from_str(&success(call(
        "demo.article.list",
        r#"{"page":1,"size":2}"#,
    )))
    .unwrap();
    assert_eq!(page["data"]["total"], 1);
    assert_eq!(page["data"]["pages"], 1);
    let items = |p: i64, size: i64| {
        call(
            "demo.article.items",
            &serde_json::json!({"page":p,"size":size}).to_string(),
        )
    };
    let first: serde_json::Value = serde_json::from_str(&success(items(1, 2))).unwrap();
    assert_eq!(first["data"], page["data"]["items"]);
    let past: serde_json::Value = serde_json::from_str(&success(items(2, 2))).unwrap();
    assert_eq!(past["data"], serde_json::json!([]));
    assert!(!items(0, 2).status.success());
    assert!(!items(i64::MAX, 2).status.success());
    assert_eq!(page["data"]["items"][0]["title"], "新标题");
    let page: serde_json::Value = serde_json::from_str(&success(call(
        "demo.article.list",
        r#"{"page":2,"size":2}"#,
    )))
    .unwrap();
    assert_eq!(page["data"]["total"], 1);
    assert_eq!(page["data"]["items"], serde_json::json!([]));
    assert!(
        !call("demo.article.list", r#"{"page":0,"size":2}"#)
            .status
            .success()
    );
    assert!(
        !call("demo.article.list", r#"{"page":1,"size":101}"#)
            .status
            .success()
    );
    success(call("demo.article.remove", &input));
    let output = call("demo.article.read", &input);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("NotFound"));
}
