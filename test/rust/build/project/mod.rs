use super::*;
mod api;
mod front;
mod target;
mod testing;
mod testing_jobs;

#[test]
fn new_project_runs_and_preserves_existing_directories() {
    let root = directory("new-project").join("hello");
    let source = root.to_str().unwrap();
    success(cli(&["new", source]));
    success(cli(&["check", source]));
    let response = success(cli(&[
        "run",
        source,
        "--",
        "hello.greeting.greet",
        r#"{"name":"Dever"}"#,
    ]));
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["data"], "Hello, Dever");
    success(cli(&["inspect", source, "--links"]));
    success(cli(&["inspect", source, "--links", "--check"]));
    let app = root.join("module/hello/greeting/flow/greeting.dv");
    write_source(&app, "user-owned content").unwrap();
    assert!(!cli(&["new", source]).status.success());
    assert_eq!(fs::read_to_string(app).unwrap(), "user-owned content");
}

#[test]
fn project_rejects_flat_sources_and_removed_model_role() {
    let root = directory("flat-source-role");
    let domain = root.join("module/demo/article");
    write_source(domain.join("app/main.dever"), "").unwrap();
    write_source(
        domain.join("data/main.dever"),
        "type Article {
  title: Text
}
",
    )
    .unwrap();
    success(cli(&["check", root.to_str().unwrap()]));
    for (flat_name, suggested) in [
        ("app.dever", "flow/article.dv"),
        ("data.dever", "data/article.dv"),
        ("rule.dv", "rule/article.dv"),
    ] {
        let flat = domain.join(flat_name);
        fs::write(&flat, "").unwrap();
        let output = cli(&["check", root.to_str().unwrap()]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(suggested));
        fs::remove_file(flat).unwrap();
    }
    let old = domain.join("model/article.dv");
    write_source(&old, "type Article {title: Text}").unwrap();
    let failure = cli(&["check", root.to_str().unwrap()]);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("use the data/ source directory"));
    fs::remove_file(&old).unwrap();
    fs::remove_dir(old.parent().unwrap()).unwrap();
    let flow = domain.join("app/main.dever");
    for old_role in ["model", "demo.article.model"] {
        write_source(
            &flow,
            format!("flow total() (n:Int) {{ n = {old_role}.count() }}"),
        )
        .unwrap();
        success(cli(&["fmt", root.to_str().unwrap()]));
        let output = cli(&["check", root.to_str().unwrap()]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("count"));
    }
    write_source(&flow, "flow total() (n:Int) { n = data.count() }").unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["check", root.to_str().unwrap()]));
}

#[test]
fn invalid_tenant_commands_stop_before_project_loading() {
    for arguments in [
        vec!["tenant", "migrate", "missing-project", "0"],
        vec!["tenant", "migrate", "missing-project", "-1"],
        vec!["tenant", "migrate", "missing-project", "1", "extra"],
        vec!["tenant", "owner", "missing-project", "1", "front", "0"],
        vec![
            "tenant",
            "component",
            "unknown",
            "missing-project",
            "1",
            "demo",
        ],
    ] {
        let output = cli(&arguments);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("No such file"));
    }
}
