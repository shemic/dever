use super::*;
use dever::compiler::model::{Shape, Type};
mod auth;
mod bindings;
mod constraints;
mod crud;
mod lifecycle;
mod query;
mod scalars;
mod transaction;
mod writes;

fn project(name: &str, app: &str) -> PathBuf {
    let root = directory(name);
    for (domain, model) in [
        ("article", "type Article { title: Text }"),
        ("user", "type User { name: Text }"),
    ] {
        let path = root.join(format!("module/demo/{domain}"));
        fs::create_dir_all(&path).unwrap();
        write_source(path.join("data/main.dever"), model).unwrap();
    }
    write_source(root.join("module/demo/article/app/main.dever"), app).unwrap();
    root
}

#[test]
fn model_ids_and_generated_fields_execute_through_the_real_wire_boundary() {
    let root = project(
        "model-id-native",
        "echo(article: data.Article) (out: data.Article) { out = article }\nkey(article_id: data.id) (out: Text) { out = dever.id.toText(article_id) }\nflow taskKey(article_id: data.id) (out: Text) { out = parallel(dever.id.toText(article_id)) }",
    );
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd echo = app.echo\ncmd key = app.key\ncmd taskKey = app.taskKey",
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let article = program
        .definitions
        .iter()
        .find(|definition| definition.name == "demo.article.data.Article")
        .unwrap();
    let Shape::Record(fields) = &article.shape else {
        panic!("Model record")
    };
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["id", "created_at", "title"]
    );
    assert!(matches!(fields[0].kind, Type::ModelId(_)));
    let files = emit::emit(&program, &ownership::analyze(&program), &loaded.sources);
    let app = &files["module/d_4_demo_7_article_3_app.rs"].text;
    assert!(!app.contains("clone"), "{app}");
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    for (cmd, id) in [
        ("demo.article.key", 1),
        ("demo.article.key", i64::MAX),
        ("demo.article.taskKey", i64::MAX),
    ] {
        let output = success(
            Command::new(&artifact.binary)
                .args([cmd, &serde_json::json!({"article_id":id}).to_string()])
                .output()
                .unwrap(),
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&output).unwrap()["data"],
            id.to_string()
        );
    }
    let input =
        serde_json::json!({"article":{"id":7,"created_at":"2026-11-12T12:00:00Z","title":"文章"}});
    let output = success(
        Command::new(&artifact.binary)
            .args(["demo.article.echo", &input.to_string()])
            .output()
            .unwrap(),
    );
    let output: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["data"], input["article"]);
    for id in [
        serde_json::json!(0),
        serde_json::json!(-1),
        serde_json::json!("7"),
        serde_json::json!(7.5),
    ] {
        let mut input = input.clone();
        input["article"]["id"] = id;
        let output = Command::new(&artifact.binary)
            .args(["demo.article.echo", &input.to_string()])
            .output()
            .unwrap();
        assert!(!output.status.success(), "invalid Model ID accepted");
    }
}

#[test]
fn model_ids_are_nominal_and_model_topics_keep_separate_identity() {
    let root = project(
        "model-id-check",
        "same(left: data.id, right: data.id) (out: Bool) { out = left == right }",
    );
    let topic = root.join("module/demo/article/data");
    fs::create_dir_all(&topic).unwrap();
    fs::write(
        topic.join("revision.dever"),
        "type Revision { article_id: data.id }",
    )
    .unwrap();
    write_source(root.join("module/demo/article/app/main.dever"), "same(left: data.id, right: data.id) (out: Bool) { out = left == right }\ncopy(value: data.revision.id) (out: data.revision.id) { out = value }\npage(value: data.Page) (out: data.Page) { out = value }").unwrap();
    analyze(&root);
    for app in [
        "wrong(value: data.id) (out: demo.user.data.id) { out = value }",
        "wrong(value: data.id) (out: data.revision.id) { out = value }",
        "wrong(value: Int) (out: data.id) { out = value }",
        "wrong() (out: data.id) { out = 1 }",
        "wrong(value: data.id?) (out: Text) { out = dever.id.toText(value) }",
        "wrong(value: Int) (out: Text) { out = dever.id.toText(value) }",
    ] {
        write_source(root.join("module/demo/article/app/main.dever"), app).unwrap();
        let project = Project::load(&root).unwrap();
        assert!(
            program::check(&project.declarations, &project.modules).is_err(),
            "{app}"
        );
    }
}

#[test]
fn model_generated_fields_and_role_boundaries_cannot_be_overridden() {
    let root = project(
        "model-generated-check",
        "read(value: data.Article) (out: Text) { out = value.title }",
    );
    for model in [
        "type Article { id: Int }",
        "type Article { created_at: DateTime }",
        "type Article { title: Text }\ntype Page { total: Int }",
    ] {
        write_source(root.join("module/demo/article/data/main.dever"), model).unwrap();
        let project = Project::load(&root).unwrap();
        assert!(
            program::check(&project.declarations, &project.modules).is_err(),
            "{model}"
        );
    }
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article { title: Text }",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/domain.dever"),
        "copy(value: data.id) (out: data.id) { out = value }",
    )
    .unwrap();
    let project = Project::load(&root).unwrap();
    assert!(program::check(&project.declarations, &project.modules).is_err());
}

#[test]
fn nominal_id_references_participate_in_domain_cycle_checks() {
    let root = project(
        "model-id-domain-cycle",
        "copy(value: demo.user.data.id) (out: demo.user.data.id) { out = value }",
    );
    write_source(
        root.join("module/demo/user/app/main.dever"),
        "copy(value: demo.article.data.id) (out: demo.article.data.id) { out = value }",
    )
    .unwrap();
    let loaded = Project::load(&root).unwrap();
    let error = program::check(&loaded.declarations, &loaded.modules)
        .err()
        .unwrap();
    assert!(error.message.contains("cyclic domain"), "{error:?}");
}
