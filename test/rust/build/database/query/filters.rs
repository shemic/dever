use super::*;
use serde_json::{Value, json};

#[test]
fn sqlite_model_filters_apply_to_pages_cursors_and_writes() {
    filters(
        "sqlite-model-filters",
        json!({"type":"sqlite","path":"data/article.db"}),
    );
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_model_filters_apply_to_pages_cursors_and_writes() {
    let url = std::env::var("DEVER_TEST_POSTGRES").unwrap();
    filters(
        "postgres-model-filters",
        json!({"type":"postgres","url":url,"tls":"disabled"}),
    );
}

fn filters(name: &str, database: Value) {
    let sqlite = database["type"] == "sqlite";
    let root = directory(name);
    let domain = root.join("module/demo/article");
    write_source(domain.join("flow/article.dv"), r#"
flow add(title: Text, rank: Int, cost: Decimal) (out: data.Article) {
  out = data.create({title = title, rank = rank, cost = cost})
}
flow required(rank_value: Int) (out: data.Article) {
  out = data.get(rank == rank_value)
}
flow earliest(rank_value: Int) (out: data.Article) {
  out = data.get(rank == rank_value, order = id.asc)
}
flow page(prefix: Text, suffix: Text, minimum: Decimal, maximum: Decimal) (out: data.Page) {
  out = data.page(in(rank, [1, 2]) and between(cost, minimum, maximum) and startsWith(title, prefix) and endsWith(title, suffix) and not (title.contains("跳过") or note != null), order = cost.asc, size = 1)
}
flow scoped(store: Int, sku: Text, name: Text, take: Int) (out: List<data.Article>) {
  out = data.list(rank == store and (title == sku or title == name), order = id.asc, limit = take)
}
flow optional(term: Text?, rank_value: Int?, note_value: Text?) (out: Int) {
  out = data.count(ifSet(title.contains(term)) and ifSet(rank == rank_value) and ifSet(note == note_value))
}
flow grouped(term: Text?, n: Int?) (disj: Int, nested: Int, neg: Int, root: Int, neq: Int, plain: Int) {
  disj = data.count(rank == 3 or ifSet(title == term))
  nested = data.count(rank == 3 or (ifSet(rank == n) and ifSet(title == term)))
  neg = data.count(not (ifSet(title == term)))
  root = data.count(ifSet(rank == n) or ifSet(title == term))
  neq = data.count(ifSet(note != term))
  plain = data.count(note != term)
}
flow change(term: Text?) (out: Int) {
  out = data.update({where = rank == 3 or ifSet(title == term)}, {note = "selected"})
}
flow optionalChange(term: Text?, n: Int?) (out: Int) {
  out = data.update({where = ifSet(rank == n) or ifSet(title == term)}, {note = "optional"})
}
flow optionalDelete(n: Int?) (out: Int) {
  out = data.delete({where = not (ifSet(rank != n))})
}
flow scan(after: data.Article?, prefix: Text, suffix: Text) (out: data.Cursor) {
  out = data.cursor(startsWith(title, prefix) and endsWith(title, suffix) and not (rank == 3), after = after, order = cost.asc, size = 1)
}
flow mark(prefix: Text, suffix: Text, cost: Decimal) (out: Int) {
  out = data.update({where = in(cost, [cost]) and startsWith(title, prefix) and endsWith(title, suffix)}, {note = "marked"})
}
flow count(suffix: Text) (out: Int) {
  out = data.count(endsWith(title, suffix))
}
"#).unwrap();
    write_source(
        domain.join("data/article.dv"),
        "type Article {title: Text raw,rank: Int,cost: Decimal(20,2),note: Text?}",
    )
    .unwrap();
    write_source(domain.join("api/article.dv"), "cmd add = app.add\ncmd required = app.required\ncmd earliest = app.earliest\ncmd page = app.page\ncmd scan = app.scan\ncmd mark = app.mark\ncmd count = app.count\ncmd optional = app.optional\ncmd scoped = app.scoped\ncmd grouped = app.grouped\ncmd change = app.change\ncmd optionalChange = app.optionalChange\ncmd optionalDelete = app.optionalDelete").unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        json!({"database":{"default":database}}).to_string(),
    )
    .unwrap();
    let (project, program) = analyze(&root);
    let artifact = build::build(&project, &program, "main", Profile::Dev, None).unwrap();
    let command = || {
        let mut command = Command::new(&artifact.binary);
        command.arg("--config").arg(&config);
        command
    };
    success(command().arg("migrate").output().unwrap());
    let call = |name: &str, args: Value| -> Value {
        let text = success(
            command()
                .args([&format!("demo.article.{name}"), &args.to_string()])
                .output()
                .unwrap(),
        );
        serde_json::from_str::<Value>(&text).unwrap()["data"].clone()
    };
    let prefix = "边%a_";
    let suffix = "_尾%";
    let low = "9007199254740992.01";
    let high = "9007199254740992.02";
    for (title, rank, cost) in [
        ("边%a_x_尾%", 1, low),
        ("边%a_y_尾%", 2, high),
        ("边%a_跳过_尾%", 2, high),
        ("边%a_z_尾%", 3, high),
        ("边%a_z_尾%", 2, "9007199254740992.03"),
        ("边%a_wrong尾%", 1, low),
        ("边%Ax_尾%", 1, low),
    ] {
        call("add", json!({"title":title,"rank":rank,"cost":cost}));
    }
    assert_eq!(
        call("required", json!({"rank_value": 2}))["title"],
        "边%a_z_尾%"
    );
    assert_eq!(
        call("earliest", json!({"rank_value": 2}))["title"],
        "边%a_y_尾%"
    );
    let scoped =
        |store, take| json!({"store":store,"sku":"边%a_y_尾%","name":"边%a_z_尾%","take":take});
    let found = call("scoped", scoped(2, 10));
    let found = found.as_array().unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|row| row["rank"] == 2));
    assert_eq!(call("scoped", scoped(2, 1)), json!([found[0]]));
    assert_eq!(call("scoped", scoped(99, 10)), json!([]));
    for take in [0, -1, i64::MAX] {
        let invalid = command()
            .args(["demo.article.scoped", &scoped(2, take).to_string()])
            .output()
            .unwrap();
        assert!(!invalid.status.success());
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("InvalidData"));
    }
    let miss = command()
        .args(["demo.article.required", r#"{"rank_value":99}"#])
        .output()
        .unwrap();
    assert!(!miss.status.success());
    assert!(String::from_utf8_lossy(&miss.stderr).contains("NotFound"));
    let args = json!({"prefix":prefix,"suffix":suffix,"minimum":low,"maximum":high});
    assert_eq!(call("optional", json!({})), 7);
    assert_eq!(call("optional", json!({"term":"%a_", "rank_value":2})), 3);
    assert_eq!(call("optional", json!({"note_value":"absent"})), 0);
    let page = call("page", args.clone());
    assert_eq!(page["total"], 2);
    assert_eq!(page["items"][0]["title"], "边%a_x_尾%");
    let first = call(
        "scan",
        json!({"after":null,"prefix":prefix,"suffix":suffix}),
    );
    assert_eq!(first["items"][0]["title"], "边%a_x_尾%");
    assert_eq!(first["has_more"], true);
    let second = call(
        "scan",
        json!({"after":first["next"],"prefix":prefix,"suffix":suffix}),
    );
    assert_eq!(second["items"][0]["cost"], high);
    assert_eq!(
        call("mark", json!({"prefix":prefix,"suffix":suffix,"cost":low})),
        1
    );
    assert_eq!(call("page", args)["total"], 1);
    assert_eq!(call("count", json!({"suffix":""})), 7);
    assert_eq!(call("count", json!({"suffix":"' OR 1=1 --"})), 0);
    if sqlite {
        for title in ["边%a_z_尾%\0后续", "边%a_z\0_尾%"] {
            call("add", json!({"title":title,"rank":1,"cost":low}));
        }
        assert_eq!(call("count", json!({"suffix":suffix})), 7);
        assert_eq!(call("count", json!({"suffix":"\0_尾%"})), 1);
    }
    let total = if sqlite { 9 } else { 7 };
    for cmd in ["optionalChange", "optionalDelete"] {
        let invalid = command()
            .args([&format!("demo.article.{cmd}"), "{}"])
            .output()
            .unwrap();
        assert!(!invalid.status.success());
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("InvalidData"));
    }
    assert_eq!(call("optional", json!({"note_value":"optional"})), 0);
    let empty = call("grouped", json!({}));
    assert_eq!(empty["disj"], 1);
    assert_eq!(empty["nested"], 1);
    assert_eq!(empty["neg"], total);
    assert_eq!(empty["root"], total);
    assert_eq!(call("change", json!({})), 1);
    let selected = call("grouped", json!({"term":"selected"}));
    assert_eq!(selected["neq"], total - 1);
    assert_eq!(selected["neq"], selected["plain"]);
    assert_eq!(call("grouped", json!({"n":2}))["nested"], 4);
    assert_eq!(call("optionalChange", json!({"n":3})), 1);
    assert_eq!(call("optionalDelete", json!({"n":3})), 1);
}

#[test]
fn model_filters_reject_invalid_fields_types_and_lists() {
    let root = directory("invalid-model-filters");
    let domain = root.join("module/demo/article");
    write_source(
        domain.join("data/article.dv"),
        "type Article { title: Text, rank: Int }",
    )
    .unwrap();
    let path = domain.join("flow/article.dv");
    for condition in [
        "in(title, [])",
        "in(title, [1])",
        "in(rank, values)",
        "between(title, 1, 2)",
        "startsWith(id, \"a\")",
        "endsWith(title, null)",
        "not (missing == \"a\")",
    ] {
        write_source(
            &path,
            format!(
                "flow scan(values: List<Text>) (out: Int) {{\n out = data.count({condition})\n}}"
            ),
        )
        .unwrap();
        let project = Project::load(&root).unwrap();
        assert!(project.diagnostics.is_empty(), "{condition}");
        assert_eq!(
            program::check(&project.declarations, &project.modules)
                .err()
                .unwrap()
                .code,
            "C005",
            "{condition}"
        );
    }
}
