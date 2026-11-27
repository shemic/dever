use super::*;
mod data_migration;
mod migration;

#[test]
fn composite_upsert_and_foreign_keys_execute_in_the_database() {
    let root = project(
        "model-index-native",
        r#"
flow save(user_id: demo.user.data.id, category: Text?, title: Text) (id: data.id, author: demo.user.data.id, saved_title: Text)
| step | kind | do |
| row | data | data.upsert({category = category, user_id = user_id}, {title = title}, {title = title}) |
| id | calc | row.id |
| author | calc | row.user_id |
| saved_title | calc | row.title |
flow create(user_id: demo.user.data.id, category: Text?, title: Text) (id: data.id)
| step | kind | do |
| row | data | data.create({user_id = user_id, category = category, title = title}) |
| id | calc | row.id |
flow remove(article_id: data.id) (out: Int)
| step | kind | do |
| out | data | data.delete(article_id) |
flow defaultUser() (id: data.id, user_id: demo.user.data.id)
| step | kind | do |
| row | data | data.create({title = "default user"}) |
| id | calc | row.id |
| user_id | calc | row.user_id |
"#,
    );
    write_source(root.join("module/demo/article/data/main.dever"), "type Article { user_id: demo.user.data.id default 1, category: Text?, title: Text, parent_id: data.id? }\nunique(user_id, category)\nindex(title, created_at)").unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd save = app.save\ncmd create = app.create\ncmd remove = app.remove\ncmd defaultUser = app.defaultUser",
    )
    .unwrap();
    write_source(
        root.join("module/demo/user/app/main.dever"),
        r#"
flow create(name: Text) (out: data.User)
| step | kind | do |
| out | data | data.create({name = name}) |
flow remove(user_id: data.id) (out: Int)
| step | kind | do |
| out | data | data.delete(user_id) |
"#,
    )
    .unwrap();
    fs::write(
        root.join("module/demo/user/api.dever"),
        "cmd create = app.create\ncmd remove = app.remove",
    )
    .unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        r#"{"database":{"default":{"type":"sqlite","path":"data/model.db"}}}"#,
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let formatted = dever::compiler::format::format(
        &loaded
            .declarations
            .iter()
            .filter(|d| matches!(d, dever::syntax::ast::Declaration::Index { .. }))
            .cloned()
            .collect::<Vec<_>>(),
    );
    assert!(formatted.contains("unique(user_id, category)"));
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
    let data = |name: &str, input| {
        serde_json::from_str::<serde_json::Value>(&success(call(name, input))).unwrap()["data"]
            .clone()
    };
    let user = data("demo.user.create", serde_json::json!({"name":"author"}));
    let default = data("demo.article.defaultUser", serde_json::json!({}));
    assert_eq!(default["user_id"], user["id"]);
    assert_eq!(
        data(
            "demo.article.remove",
            serde_json::json!({"article_id":default["id"]})
        ),
        1
    );
    let key = serde_json::json!({"user_id":user["id"],"category":" news ","title":"first"});
    let first = data("demo.article.save", key.clone());
    let mut updated = key.clone();
    updated["title"] = "updated".into();
    let second = data("demo.article.save", updated);
    assert_eq!(first["id"], second["id"]);
    assert_eq!(second["saved_title"], "updated");
    assert_eq!(second["author"], user["id"]);
    for input in [
        key,
        serde_json::json!({"user_id":999,"category":"bad","title":"missing parent"}),
    ] {
        let output = call("demo.article.create", input);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Constraint"));
    }
    let output = call(
        "demo.article.save",
        serde_json::json!({"user_id":user["id"],"category":null,"title":"null key"}),
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("InvalidData"));
    assert!(
        !call(
            "demo.user.remove",
            serde_json::json!({"user_id":user["id"]})
        )
        .status
        .success()
    );
    assert_eq!(
        data(
            "demo.article.remove",
            serde_json::json!({"article_id":first["id"]})
        ),
        1
    );
    assert_eq!(
        data(
            "demo.user.remove",
            serde_json::json!({"user_id":user["id"]})
        ),
        1
    );
    // 真实 catalog 验证外键默认索引与复合前缀去重。
    dever_runtime::task::run(true, 8, async |scope| {
        let database = dever_runtime::database::Database::sqlite(
            &root.join("data/model.db"),
            false,
            dever_runtime::database::Options {
                max_page_size: 100,
                max_connections: 1,
                wait_timeout: std::time::Duration::from_secs(5),
                io_timeout: std::time::Duration::from_secs(30),
            },
            None,
        )
        .await
        .unwrap();
        let mut executor = database.acquire().await.unwrap();
        let indexes = executor
            .query(
                scope,
                "SELECT name FROM pragma_index_list('demo_article') ORDER BY name".into(),
                vec![],
                |row| row.get::<String>(0),
            )
            .await
            .unwrap();
        assert_eq!(
            indexes,
            [
                "demo_article__compound_0",
                "demo_article__compound_1",
                "demo_article_parent_id_idx"
            ]
        );
        Ok::<_, std::convert::Infallible>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn invalid_indexes_and_cross_database_references_are_rejected() {
    let root = project(
        "model-index-errors",
        "copy(value: data.Article) (out: data.Article) { out = value }",
    );
    for model in [
        "type Article { title: Text }\nindex(missing)",
        "type Article { title: Text }\nunique(title, title)",
        "type Article { title: Text }\nindex(title)\nunique(title)",
        "database archive\ntype Article { user_id: demo.user.data.id }",
        "global type Article { user_id: demo.user.data.id }",
        "type Article { title: Text external }",
        "type Article { user_id: demo.user.data.id external }",
        "global type Article { user_id: demo.user.data.id external }",
        "type Article { title: Text from title }",
        "type Article { title: Text, heading: Text from title }",
        "type Article { title: Text from old_title, heading: Text from old_title }",
        "type Article { title: Text }\nseed {{title = \"x\"}}",
        "type Article { title: Text unique }\nseed {{id = 1,title = \"x\"}}",
        "type Article { title: Text(3,10) unique }\nseed {{title = \"x\"}}",
        "type Article { title: Text? unique }\nseed {{title = null}}",
    ] {
        write_source(root.join("module/demo/article/data/main.dever"), model).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{model}");
        let error = program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap();
        assert_eq!(error.code, "C005", "{error:?}");
    }
}

#[test]
fn model_wire_checks_stored_fields_without_traversing_virtual_relations() {
    let root = project(
        "model-relation-wire",
        "flow read(article_id: data.id) (out: data.Article?)\n| step | kind | do |\n| out | data | data.first(id == article_id) |",
    );
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article { title: Text, category_id: data.category.id? }",
    )
    .unwrap();
    fs::create_dir_all(root.join("module/demo/article/data")).unwrap();
    fs::write(
        root.join("module/demo/article/data/category.dever"),
        "type Category { name: Text }",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd read = app.read",
    )
    .unwrap();
    // 关联目标的私有字段不在 Article 的协议里。自身存储字段的限制仍须保留。
    fs::write(
        root.join("module/demo/article/data/category.dever"),
        "type Category { private name: Text }",
    )
    .unwrap();
    analyze(&root);
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article { private title: Text, category_id: data.category.id? }",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    let error = program::check(&loaded.declarations, &loaded.modules)
        .err()
        .unwrap();
    assert_eq!(error.code, "C006", "{error:?}");
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article { title: Text, category_id: data.category.id? }",
    )
    .unwrap();
    write_source(root.join("module/demo/article/app/main.dever"), "type Envelope { article:data.Article, key:Secret }\necho(value:Envelope) (out:Envelope) {out=value}").unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd echo=app.echo",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    let error = program::check(&loaded.declarations, &loaded.modules)
        .err()
        .unwrap();
    assert_eq!(error.code, "C005", "{error:?}");
    assert!(error.message.contains("Secret"), "{error:?}");
}

#[test]
fn postgres_constraint_indexes_are_unique_across_model_tables() {
    let root = project(
        "model-pg-names",
        "flow read() (out: data.Article?)\n| step | kind | do |\n| out | data | data.first() |",
    );
    for (domain, model) in [("article", "Article"), ("user", "User")] {
        fs::write(
            root.join(format!("module/demo/{domain}/data/main.dever")),
            format!("type {model} {{ slug: Text unique }}"),
        )
        .unwrap();
    }
    let (loaded, program) = analyze(&root);
    let generated = emit::emit(&program, &ownership::analyze(&program), &loaded.sources);
    let text = generated
        .values()
        .map(|file| file.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for table in ["demo_article", "demo_user"] {
        assert!(text.contains(&format!("{table}_pkey")));
        assert!(text.contains(&format!("_dever_unique_{table}_2")));
    }
    assert!(!text.contains("_dever_pk"));
    assert!(!text.contains("_dever_unique_2"));
}
