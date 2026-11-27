use super::*;

#[test]
fn constants_resolve_across_files_keep_navigation_and_invalidate_builds() {
    let root = directory("constants");
    let domain = root.join("module/demo/pricing");
    fs::create_dir_all(domain.join("app")).unwrap();
    let values = domain.join("app/values.dever");
    fs::write(&values, "const amount = 42").unwrap();
    write_source(
        domain.join("app/main.dever"),
        "const price = amount\nquote() (out: Int) { out = price }",
    )
    .unwrap();
    fs::write(domain.join("api.dever"), "cmd quote = app.quote").unwrap();
    let path = root.to_str().unwrap();
    success(cli(&["fmt", path]));
    success(cli(&["fmt", path, "--check"]));
    success(cli(&["check", path]));
    let load = || -> serde_json::Value {
        serde_json::from_str(&success(cli(&["inspect", path, "--json"]))).unwrap()
    };
    let index = load();
    assert_eq!(
        index["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["kind"] == "constant")
            .count(),
        2
    );
    assert_eq!(
        index["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "reference")
            .count(),
        2
    );
    let selected: serde_json::Value = serde_json::from_str(&success(cli(&[
        "inspect",
        path,
        "--json",
        "--symbol",
        "demo.pricing.app.price",
        "--depth",
        "1",
    ])))
    .unwrap();
    assert_eq!(selected["symbols"].as_array().unwrap().len(), 3);
    for (name, expected) in [("before", 42), ("after", 43)] {
        fs::write(&values, format!("const amount = {expected}\n")).unwrap();
        let binary = root.join(name);
        success(cli(&[
            "build",
            path,
            "--profile",
            "dev",
            "--output",
            binary.to_str().unwrap(),
        ]));
        let output: serde_json::Value = serde_json::from_str(&success(
            Command::new(binary)
                .args(["demo.pricing.quote", "{}"])
                .output()
                .unwrap(),
        ))
        .unwrap();
        assert_eq!(output["data"], expected);
    }
    assert_ne!(index["files"], load()["files"]);
    fs::write(&values, "const amount: Int = true\n").unwrap();
    let broken = load();
    assert!(broken["symbols"].as_array().unwrap().is_empty(), "{broken}");
    assert!(!broken["diagnostics"].as_array().unwrap().is_empty());
}

#[test]
fn constant_references_obey_roles_and_participate_in_domain_cycles() {
    let root = directory("constant-access");
    let first = root.join("module/demo/first");
    let second = root.join("module/demo/second");
    for path in [&first, &second] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(first.join("domain.dever"), "const private_price = 8").unwrap();
    write_source(
        first.join("app/main.dever"),
        "const price = domain.private_price",
    )
    .unwrap();
    write_source(
        second.join("app/main.dever"),
        "const count = 2\nquote() (out: Int) { out = first.price }",
    )
    .unwrap();
    analyze(&root);
    write_source(
        first.join("app/main.dever"),
        "const price = domain.private_price\nconst quantity = second.count",
    )
    .unwrap();
    let project = Project::load(&root).unwrap();
    let error = program::check(&project.declarations, &project.modules)
        .err()
        .unwrap();
    assert_eq!(error.code, "C010");
    write_source(
        first.join("app/main.dever"),
        "const price = domain.private_price",
    )
    .unwrap();
    write_source(
        second.join("app/main.dever"),
        "quote() (out: Int) { out = demo.first.domain.private_price }",
    )
    .unwrap();
    let project = Project::load(&root).unwrap();
    let error = program::check(&project.declarations, &project.modules)
        .err()
        .unwrap();
    assert_eq!(error.code, "C003");
    write_source(second.join("app/main.dever"), "const price = first.price").unwrap();
    write_source(first.join("app/main.dever"), "const price = second.price").unwrap();
    let project = Project::load(&root).unwrap();
    assert_eq!(
        program::check(&project.declarations, &project.modules)
            .err()
            .unwrap()
            .code,
        "C010"
    );
}
