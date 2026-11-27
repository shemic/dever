use super::*;

#[test]
fn data_methods_apply_text_rules_by_column() {
    let root = directory("data-text-conditions");
    let domain = root.join("module/demo/article");
    write_source(domain.join("data/article.dv"), "type Article {title: Text(2,12) lower, code: Text? upper, label: Text, signature: Text raw}").unwrap();
    write_source(domain.join("flow/article.dv"), r#"
flow probe(term: Text, code: Text?, missing: Text?) (stored: Text, hit: Bool, kept: Bool, optional: Bool, skipped: Bool, fragment: Bool, short: Bool, updated: Int, removed: Int) {
  row = data.create({title = term, code = code, label = " Label ", signature = " Raw "})
  stored = row.title
  hit = data.exists(title == term and code == code and label == " Label ")
  kept = data.exists(signature == " Raw " and signature != "Raw")
  optional = data.exists(ifSet(title == code))
  skipped = data.exists(ifSet(title == missing))
  fragment = data.exists(title.contains(" É "))
  short = data.exists(title == " ")
  terms = [term, "Other"]
  updated = data.update({where = in(title, terms)}, {code = missing})
  removed = data.delete({where = title == term and code == missing})
}
"#).unwrap();
    write_source(domain.join("api/article.dv"), "cmd probe = app.probe").unwrap();
    let config = root.join("config/setting.json");
    write_source(
        &config,
        r#"{"database":{"default":{"type":"sqlite","path":"data/probe.db"}}}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let (loaded, program) = analyze(&root);
    let binary = build::build(&loaded, &program, "main", Profile::Dev, None)
        .unwrap()
        .binary;
    let run = |args: &[&str]| {
        success(
            Command::new(&binary)
                .arg("--config")
                .arg(&config)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    run(&["migrate"]);
    let out: serde_json::Value = serde_json::from_str(&run(&[
        "demo.article.probe",
        r#"{"term":"　Écho  ","code":"  éCHO　","missing":null}"#,
    ]))
    .unwrap();
    assert_eq!(
        out["data"],
        serde_json::json!({"stored":"écho","hit":true,"kept":true,"optional":true,"skipped":true,"fragment":false,"short":false,"updated":1,"removed":1})
    );
}

#[test]
fn data_text_input_normalizes_before_the_function_body() {
    let root = project(
        "data-text-input",
        "flow checkName(account:data.title, password:Text) (name:Text, original:Text) { name = account\noriginal = password }",
    );
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article {title:Text(1,4) lower unique}",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd account = app.checkName",
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let call = |name: &str| {
        Command::new(&artifact.binary)
            .args([
                "demo.article.account",
                &serde_json::json!({"account":name,"password":"  XyZ  "}).to_string(),
            ])
            .output()
            .unwrap()
    };
    let value: serde_json::Value = serde_json::from_str(&success(call("　É雪  "))).unwrap();
    assert_eq!(
        value["data"],
        serde_json::json!({"name":"é雪","original":"  XyZ  "})
    );
    for invalid in ["　 ", "12345"] {
        let error = call(invalid);
        assert!(!error.status.success());
        assert!(
            String::from_utf8_lossy(&error.stdout).contains("Invalid")
                || String::from_utf8_lossy(&error.stderr).contains("Invalid"),
            "{:?}",
            error
        );
    }
}

#[test]
fn model_bytes_move_owned_buffers_and_preserve_shared_inputs() {
    bytes_storage(serde_json::json!({"type":"sqlite","path":"data/model.db"}));
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_model_bytes_preserve_owned_shared_and_optional_values() {
    bytes_storage(serde_json::json!({
        "type":"postgres","url":std::env::var("DEVER_TEST_POSTGRES").unwrap(),
        "tls":"disabled","max_connections":1
    }));
}

fn bytes_storage(database: serde_json::Value) {
    let root = project(
        "model-bytes-storage",
        r#"
flow save(text: Text) (out: Text)
| step | kind | do |
| content | calc | dever.bytes.fromText(text) |
| row | data | data.create({content = content, optional = null}) |
| out | calc | dever.bytes.toText(row.content) |
flow copy(article_id: data.id) (out: Text, original: Text, optional: Text)
| step | kind | do |
| source | data | data.get(article_id) |
| row | data | data.create({content = source.content, optional = source.content}) |
| optional_content | calc | row.optional |
| - | check | optional_content != null else NotFound |
| out | calc | dever.bytes.toText(row.content) |
| original | calc | dever.bytes.toText(source.content) |
| optional | calc | dever.bytes.toText(optional_content) |
"#,
    );
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article {content:Bytes(0,65536),optional:Bytes?}",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd save = app.save\ncmd copy = app.copy",
    )
    .unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    fs::write(
        &config,
        serde_json::json!({"database":{"default":database}}).to_string(),
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let generated = emit::emit(&program, &ownership::analyze(&program), &loaded.sources);
    assert!(
        generated
            .values()
            .all(|file| !file.text.contains("value.to_vec()"))
    );
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let call = |arguments: &[&str]| {
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .args(arguments)
            .output()
            .unwrap()
    };
    success(call(&["migrate"]));
    for text in ["".to_owned(), "雪🙂\0".repeat(4096)] {
        let input = serde_json::json!({"text":text}).to_string();
        let out: serde_json::Value =
            serde_json::from_str(&success(call(&["demo.article.save", &input]))).unwrap();
        assert_eq!(out["data"], text);
    }
    let copied: serde_json::Value = serde_json::from_str(&success(call(&[
        "demo.article.copy",
        r#"{"article_id":2}"#,
    ])))
    .unwrap();
    for field in ["out", "original", "optional"] {
        assert_eq!(copied["data"][field], "雪🙂\0".repeat(4096));
    }
}

#[test]
fn model_writes_use_proven_ranges_and_still_reject_unknown_invalid_values() {
    let root = project(
        "model-proven-ranges",
        r#"
flow known(amount: Int >= 0 and <= 10, flag: Bool?, note: Text?) (out: data.Article)
| step | kind | do |
| out | data | data.create({amount = amount, flag = flag, note = note}) |
flow copy(article_id: data.id) (out: data.Article)
| step | kind | do |
| row | data | data.get(article_id) |
| out | data | data.create({amount = row.amount, flag = row.flag, note = row.note}) |
flow unknown(amount: Int) (out: data.Article)
| step | kind | do |
| out | data | data.create({amount = amount}) |
flow defaultAmount() (out: data.Article)
| step | kind | do |
| out | data | data.create({}) |
flow count() (out: Int)
| step | kind | do |
| out | data | data.count() |
"#,
    );
    write_source(
        root.join("module/demo/article/data/main.dever"),
        "type Article { amount: Int >= 0 and <= 10 default 7, flag: Bool?, note: Text? raw }",
    )
    .unwrap();
    fs::write(
        root.join("module/demo/article/api.dever"),
        "cmd known = app.known\ncmd copy = app.copy\ncmd unknown = app.unknown\ncmd defaultAmount = app.defaultAmount\ncmd count = app.count",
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
    let generated = emit::emit(&program, &ownership::analyze(&program), &loaded.sources);
    assert_eq!(
        generated
            .values()
            .map(|file| file
                .text
                .matches("Model field amount is out of range")
                .count())
            .sum::<usize>(),
        1,
        "only the unconstrained input needs a Model range check"
    );
    assert!(generated.values().all(|file| {
        !file
            .text
            .contains("value.map(|value| -> Result<_,dever_runtime::database::Error>")
    }));
    assert!(
        generated
            .values()
            .all(|file| !file.text.contains("text::TextMode::Raw"))
    );
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    success(
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .arg("migrate")
            .output()
            .unwrap(),
    );
    let call = |name: &str, input: &str| {
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .args([&format!("demo.article.{name}"), input])
            .output()
            .unwrap()
    };
    for (amount, flag, note) in [(0, None, None), (10, Some(true), Some("  原文  "))] {
        let input = serde_json::json!({"amount":amount,"flag":flag,"note":note});
        let output: serde_json::Value =
            serde_json::from_str(&success(call("known", &input.to_string()))).unwrap();
        assert_eq!(output["data"]["amount"], amount);
        assert_eq!(output["data"]["flag"], input["flag"]);
        assert_eq!(output["data"]["note"], input["note"]);
    }
    let copied: serde_json::Value =
        serde_json::from_str(&success(call("copy", r#"{"article_id":2}"#))).unwrap();
    assert_eq!(copied["data"]["amount"], 10);
    assert_eq!(copied["data"]["flag"], true);
    assert_eq!(copied["data"]["note"], "  原文  ");
    assert!(success(call("defaultAmount", "{}")).contains(r#""amount":7"#));
    for name in ["known", "unknown"] {
        for amount in [-1, 11] {
            let output = call(name, &format!(r#"{{"amount":{amount}}}"#));
            assert!(!output.status.success(), "{name} accepted {amount}");
            assert!(!output.stderr.is_empty());
        }
    }
    assert!(
        !call("known", r#"{"amount":1,"flag":"true"}"#)
            .status
            .success()
    );
    assert!(success(call("count", "{}")).contains(r#""data":4"#));
}

#[test]
fn json_defaults_share_the_runtime_validation_contract() {
    let root = project("invalid-json-defaults", "");
    for raw in [
        "{".to_owned(),
        r#"{"a":1,"\u0061":2}"#.to_owned(),
        format!("{}0{}", "[".repeat(65), "]".repeat(65)),
        format!("[{}0]", "0,".repeat(65_536)),
    ] {
        let literal = serde_json::to_string(&raw).unwrap();
        write_source(
            root.join("module/demo/article/data/main.dever"),
            format!("type Article {{content:Json default {literal}}}"),
        )
        .unwrap();
        let loaded = Project::load(&root).unwrap();
        assert!(loaded.diagnostics.is_empty());
        let error = program::check(&loaded.declarations, &loaded.modules)
            .err()
            .unwrap();
        assert!(error.message.contains("JSON"), "{}", error.message);
    }
}

#[test]
fn decimal_storage_preserves_precision_order_and_json_original_text() {
    let root = project(
        "model-scalars-native",
        r#"
flow create(amount: Decimal, discount: Decimal?, content: Json) (out: data.Article)
| step | kind | do |
| out | data | data.create({amount = amount, discount = discount, content = content}) |
flow list(minimum: Decimal) (out: data.Page)
| step | kind | do |
| out | data | data.page(amount >= minimum, order = amount.asc) |
flow count(amount: Decimal) (out: Int)
| step | kind | do |
| out | data | data.count(amount == amount) |
flow change(article_id: data.id, discount: Decimal?) (out: data.Article)
| step | kind | do |
| out | data | data.update(article_id,{discount = discount}) |
"#,
    );
    write_source(root.join("module/demo/article/data/main.dever"), r#"type Article { amount: Decimal(34,2), discount: Decimal(8,2)?, content: Json, extra: Json? default "{ \"large\":1e9999 }" }"#).unwrap();
    fs::write(root.join("module/demo/article/api.dever"), "cmd create = app.create\ncmd list = app.list\ncmd count = app.count\ncmd change = app.change").unwrap();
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
            .args([&format!("demo.article.{name}"), input])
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
    for amount in [
        "-10.25",
        "0.00",
        "2.01",
        "99999999999999999999999999999999.99",
    ] {
        let input = format!(
            r#"{{"amount":"{amount}","discount":null,"content": {{ "large":1e9999, "text":"原文" }} }}"#
        );
        let out = success(call("create", &input));
        assert!(out.contains(r#"{ "large":1e9999 }"#), "{out}");
        assert!(
            out.contains(r#"{ "large":1e9999, "text":"原文" }"#),
            "{out}"
        );
    }
    for amount in ["1.001", "100000000000000000000000000000000"] {
        assert!(
            !call(
                "create",
                &format!(r#"{{"amount":"{amount}","discount":null,"content":null}}"#)
            )
            .status
            .success()
        );
    }
    let page = success(call("list", r#"{"minimum":"-100"}"#));
    // 使用原文检查，避免测试端 JSON 库把高精度内容变成 Float。
    assert!(page.contains(r#""total":4"#), "{page}");
    let positions = [
        "-10.25",
        "\"0\"",
        "2.01",
        "99999999999999999999999999999999.99",
    ]
    .map(|value| page.find(value).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(success(call("count", r#"{"amount":"2.01"}"#)).contains(r#""data":1"#));
    let changed = success(call("change", r#"{"article_id":1,"discount":"3.50"}"#));
    assert!(changed.contains(r#""discount":"3.5""#), "{changed}");
    assert!(
        !call("change", r#"{"article_id":1,"discount":"3.501"}"#)
            .status
            .success()
    );
    assert!(
        success(call("change", r#"{"article_id":1,"discount":null}"#))
            .contains(r#""discount":null"#)
    );
}
