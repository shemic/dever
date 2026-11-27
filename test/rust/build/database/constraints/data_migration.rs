use super::*;

#[test]
fn migration_data_steps_bind_parameters_and_rollback_with_schema_changes() {
    let root = project(
        "model-data-migration",
        "flow get(article_id: data.id) (out: data.Article)\n| step | kind | do |\n| out | data | data.get(article_id) |\n",
    );
    let model = root.join("module/demo/article/data/main.dever");
    write_source(&model, "type Article { title: Text unique, obsolete: Text default \"old\" }\nseed { {title = \"initial\"} }").unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd get = app.get",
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
    let build = || {
        let (loaded, program) = analyze(&root);
        build::build(&loaded, &program, "main", Profile::Dev, None).unwrap()
    };
    let migrate = |binary: &Path| {
        Command::new(binary)
            .arg("--config")
            .arg(&config)
            .arg("migrate")
            .output()
            .unwrap()
    };
    let read = |binary: &Path| {
        let out = success(
            Command::new(binary)
                .arg("--config")
                .arg(&config)
                .args(["demo.article.get", r#"{"article_id":1}"#])
                .output()
                .unwrap(),
        );
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["data"].clone()
    };
    let original = build();
    success(migrate(&original.binary));
    let initial = read(&original.binary);
    let old_binary = root.join("original");
    fs::copy(&original.binary, &old_binary).unwrap();
    drop(original);
    let migration = r#"
type Article { title: Text unique, copies: Int default 0 }
migrate rewrite {
    before {
        sqlite = "UPDATE demo_article SET title = title || ?1 WHERE obsolete = ?2"
        postgres = "UPDATE demo_article SET title = title || $1 WHERE obsolete = $2"
        parameters = ["'; -- _dever_history", "old"]
    }
    drop obsolete
    after {
        sqlite = "UPDATE demo_article SET copies = copies + ?1"
        postgres = "UPDATE demo_article SET copies = copies + $1"
        parameters = [2]
    }
}
"#;
    // after 失败时，before 的数据改写和删列都必须回滚。
    write_source(
        &model,
        migration.replace("copies = copies + ?1", "missing = ?1"),
    )
    .unwrap();
    let failed = build();
    assert!(!migrate(&failed.binary).status.success());
    assert_eq!(read(&old_binary), initial);
    drop(failed);
    write_source(&model, migration).unwrap();
    let valid = build();
    success(migrate(&valid.binary));
    success(migrate(&valid.binary));
    let updated = read(&valid.binary);
    assert_eq!(updated["title"], "initial'; -- _dever_history");
    assert_eq!(updated["copies"], 2);
    assert!(updated.get("obsolete").is_none());
    assert_eq!(updated["id"], initial["id"]);
    assert_eq!(updated["created_at"], initial["created_at"]);
    let valid_binary = root.join("valid");
    fs::copy(&valid.binary, &valid_binary).unwrap();
    drop(valid);
    // 已执行参数也是历史内容；改写必须失败，不能重跑迁移。
    write_source(
        &model,
        migration.replace("parameters = [2]", "parameters = [3]"),
    )
    .unwrap();
    let changed = build();
    let failed = migrate(&changed.binary);
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr)
            .contains("applied migration content or order changed")
    );
    assert_eq!(read(&valid_binary), updated);
}

#[test]
fn migration_sql_uses_library_parsing_and_rejects_invalid_boundaries() {
    let root = project("model-data-sql-check", "");
    let path = root.join("module/demo/article/data/main.dever");
    let source = |sqlite: &str, postgres: &str, parameters: &str| {
        format!(
            "type Article {{ title: Text }}\nmigrate rewrite {{ after {{ sqlite = {}, postgres = {}, parameters = {parameters} }} }}",
            serde_json::to_string(sqlite).unwrap(),
            serde_json::to_string(postgres).unwrap()
        )
    };
    for (sqlite, postgres, parameters) in [
        (
            "UPDATE demo_article SET title=?1 /* ; ?2 */",
            "UPDATE demo_article SET title=$1",
            "[\"ok\"]",
        ),
        (
            "INSERT INTO demo_article (created_at,title) VALUES (?1,?2)",
            "INSERT INTO demo_article (created_at,title) VALUES ($1,$2)",
            "[-1,\"text\"]",
        ),
        (
            "DELETE FROM demo_article WHERE title='?1'",
            "DELETE FROM demo_article WHERE title=$$$_dever_history$$",
            "[]",
        ),
    ] {
        write_source(&path, source(sqlite, postgres, parameters)).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        program::check(&loaded.declarations, &loaded.modules).unwrap();
        let formatted = dever::compiler::format::definitions(
            loaded
                .declarations
                .iter()
                .filter(|d| loaded.modules[d.span().source].domain == "article"),
        );
        write_source(&path, &formatted).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty());
        assert_eq!(
            formatted,
            dever::compiler::format::definitions(
                loaded
                    .declarations
                    .iter()
                    .filter(|d| loaded.modules[d.span().source].domain == "article")
            )
        );
    }
    for (sqlite, postgres, parameters) in [
        (
            "UPDATE demo_article SET title=?2",
            "UPDATE demo_article SET title=$1",
            "[\"x\"]",
        ),
        (
            "UPDATE demo_article SET title=?1",
            "UPDATE demo_article SET title=$2",
            "[\"x\"]",
        ),
        (
            "UPDATE demo_article SET title=?1",
            "UPDATE demo_article SET title=$1",
            "[\"x\",2]",
        ),
        (
            "UPDATE demo_article SET title=?",
            "UPDATE demo_article SET title=$1",
            "[\"x\"]",
        ),
        (
            "UPDATE demo_article SET title=$1",
            "UPDATE demo_article SET title=$1",
            "[\"x\"]",
        ),
        (
            "UPDATE demo_article SET title=:name",
            "UPDATE demo_article SET title=$1",
            "[\"x\"]",
        ),
        (
            "UPDATE demo_article SET title='x'; DELETE FROM demo_article",
            "DELETE FROM demo_article",
            "[]",
        ),
        ("UPDATE demo_article SET", "DELETE FROM demo_article", "[]"),
        ("DROP TABLE demo_article", "DELETE FROM demo_article", "[]"),
        (
            "UPDATE \"_dever_history\" SET name='x'",
            "DELETE FROM demo_article",
            "[]",
        ),
        (
            "UPDATE demo_article SET title=(SELECT name FROM sqlite_schema LIMIT 1)",
            "DELETE FROM demo_article",
            "[]",
        ),
        (
            "DELETE FROM demo_article",
            "DELETE FROM pg_catalog.pg_class",
            "[]",
        ),
        (
            "DELETE FROM demo_article",
            "UPDATE demo_article SET title=$1",
            "[1.2]",
        ),
        (
            "DELETE FROM demo_article",
            "UPDATE demo_article SET title=$1",
            "[1e999]",
        ),
    ] {
        write_source(&path, source(sqlite, postgres, parameters)).unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(
            program::check(&loaded.declarations, &loaded.modules).is_err(),
            "{sqlite} / {postgres} / {parameters}"
        );
    }
}
