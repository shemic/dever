use super::*;
use std::sync::OnceLock;

pub(crate) fn executable(domain: &Path) {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    let binary=BINARY.get_or_init(|| {
        let root=directory("worker-fixture");
        fs::write(root.join("Cargo.toml"),"[package]\nname=\"worker-fixture\"\nversion=\"0.0.1\"\nedition=\"2024\"\n[workspace]\n[[bin]]\nname=\"worker-fixture\"\npath=\"main.rs\"\n[dependencies]\nserde_json=\"=1.0.145\"\n").unwrap();
        fs::write(root.join("main.rs"),include_str!("worker_fixture.rs.txt")).unwrap();
        success(Command::new("cargo").args(["+1.95.0","build","--offline","--release"]).env("CARGO_TARGET_DIR",root.join("target")).current_dir(&root).output().unwrap());
        root.join("target/release/worker-fixture")
    });
    fs::create_dir_all(domain.join("bin")).unwrap();
    fs::copy(binary, domain.join("bin/worker")).unwrap();
}

#[test]
fn external_worker_reuses_typed_session_settings_and_embedded_image() {
    let root = project(
        "worker-native",
        "add(value: Int) (out: Int, calls: Int)\necho(value: Text) (out: Text)\nunit() ()",
        "setting { offset: Int, token: Secret }\nexternal exec \"bin/worker\" {}",
        "flow start() (out: Int, calls: Int, text: Text)\n| step | kind | do |\n| first | port | port.add(30) |\n| next | port | port.add(first.out) |\n| out | calc | next.out |\n| calls | calc | next.calls |\n| text | port | port.echo(\"中文\") |\n| - | port | port.unit() |",
    );
    let domain = root.join("module/demo/service");
    executable(&domain);
    fs::create_dir(root.join("config")).unwrap();
    fs::write(
        root.join("config/setting.json"),
        r#"{"adapter":{"demo.service":{"setting":{"offset":6,"token":"private setting"}}}}"#,
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(
        &loaded,
        &program,
        "demo.service.app.start",
        Profile::Dev,
        None,
    )
    .unwrap();
    let resources = fs::read_to_string(artifact.directory.join("external.rs")).unwrap();
    assert_eq!(resources.matches("static IMAGE_").count(), 1);
    let output = root.join("published");
    artifact.publish(&output).unwrap();
    fs::remove_file(domain.join("bin/worker")).unwrap();
    let text = run(&output);
    assert!(
        text.contains("42") && text.contains("2") && text.contains("中文"),
        "{text}"
    );
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["fmt", root.to_str().unwrap(), "--check"]));
    let index: serde_json::Value = serde_json::from_str(&success(cli(&[
        "inspect",
        root.to_str().unwrap(),
        "--json",
    ])))
    .unwrap();
    assert_eq!(index["worker_contracts"].as_array().unwrap().len(), 1);
    assert_eq!(
        index["worker_contracts"][0]["operations"],
        serde_json::json!(["add", "echo", "unit"])
    );
}

#[test]
fn external_worker_decodes_declared_errors_and_rejects_range_violations() {
    for (name, port, call, expected) in [
        (
            "error",
            "type Error { error Rejected(message: Text) }\nfail() (out: Int) fails Error",
            "fail",
            "demo.service.port.Error.Rejected",
        ),
        (
            "range",
            "invalid() (out: Int >= 0 and <= 100)",
            "invalid",
            "out is outside its declared range",
        ),
    ] {
        let root = project(
            &format!("worker-{name}"),
            port,
            "external exec \"bin/worker\" {}",
            &format!(
                "flow start() (out: Int)\n| step | kind | do |\n| out | port | port.{call}() |"
            ),
        );
        executable(&root.join("module/demo/service"));
        let (loaded, program) = analyze(&root);
        let artifact = build::build(
            &loaded,
            &program,
            "demo.service.app.start",
            Profile::Dev,
            None,
        )
        .unwrap();
        let resources = root.join("runtime-resources");
        fs::create_dir(&resources).unwrap();
        let output = Command::new(&artifact.binary)
            .env("TMPDIR", &resources)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
        assert_eq!(
            fs::read_dir(&resources).unwrap().count(),
            0,
            "failed Worker left runtime resources"
        );
    }
}

#[test]
fn external_worker_rejects_nonportable_ports_and_mixed_implementation() {
    for (name, port, adapter) in [
        (
            "payload-choice",
            "type State { Value(value: Text) }\nread(value: State) (out: Text)",
            "external exec \"bin/worker\" {}",
        ),
        (
            "error-choice",
            "type State { Ready, error Failed }\nread(value: State) (out: Text)",
            "external exec \"bin/worker\" {}",
        ),
        (
            "secret",
            "read(value: Secret) (out: Text)",
            "external exec \"bin/worker\" {}",
        ),
        (
            "resource",
            "read(value: Bytes) (out: Text)",
            "external exec \"bin/worker\" {}",
        ),
        (
            "mixed",
            "read() (out: Text)",
            "external exec \"bin/worker\" {}\nhelper() (out: Int) { out = 1 }",
        ),
        (
            "duplicate",
            "read() (out: Text)",
            "external exec \"bin/worker\" {}\nexternal exec \"bin/other\" {}",
        ),
    ] {
        let root = project(
            &format!("worker-reject-{name}"),
            port,
            adapter,
            "start() (out: Int) { out = 1 }",
        );
        let loaded = Project::load(&root).unwrap();
        assert!(
            !loaded.diagnostics.is_empty()
                || program::check(&loaded.declarations, &loaded.modules).is_err(),
            "{name}"
        );
    }
}

#[test]
fn external_worker_captures_business_payload_without_losing_error_obligation() {
    let root = project(
        "worker-capture",
        "type Error { error Rejected(message: Text) }\nfail() (out: Int) fails Error",
        r#"external exec "bin/worker" {}"#,
        r#"type Attempt { Done(out: Int), error Failed(error: port.Error) }
flow start() (out: Attempt)
| step | kind | do |
| out | port | result(port.fail()) |
"#,
    );
    executable(&root.join("module/demo/service"));
    let (loaded, program) = analyze(&root);
    let artifact = build::build(
        &loaded,
        &program,
        "demo.service.app.start",
        Profile::Dev,
        None,
    )
    .unwrap();
    assert!(run(&artifact.binary).contains("business rejection"));
}

fn sdk_contract(name: &str) -> (PathBuf, PathBuf) {
    let root = project(
        name,
        r#"
        type Error { error Rejected(message: Text) }
        type ToolName { Add, Multiply }
        tool(value: ToolName, maybe: ToolName?, items: List<ToolName>) (out: ToolName)
        echo(value: Int, label: Text?, items: List<Int>) (out: Int, name: Text?)
        fail() (out: Int) fails Error
        hang() ()
        invalid() (out: Int >= 0 and <= 100)
        raw(value: Json) (out: Json)
        floating(value: Float) (out: Float)
        "#,
        r#"setting { marker: Text }
        external exec "bin/worker" {}"#,
        "start() (out: Int) { out = 1 }",
    );
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["check", root.to_str().unwrap()]));
    let index: serde_json::Value = serde_json::from_str(&success(cli(&[
        "inspect",
        root.to_str().unwrap(),
        "--json",
    ])))
    .unwrap();
    let manifest = root.join("manifest.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&index["worker_contracts"][0]).unwrap(),
    )
    .unwrap();
    (root, manifest)
}

#[test]
fn worker_sdks_use_the_compilers_exact_port_manifest() {
    let (root, manifest) = sdk_contract("worker-sdks");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let go = root.join("go");
    fs::create_dir(&go).unwrap();
    fs::write(go.join("go.mod"),format!("module sdkfixture\ngo 1.25.0\nrequire dever/component v0.0.1\nreplace dever/component => {}\n",repository.join("sdk/go").display())).unwrap();
    fs::write(
        go.join("main.go"),
        include_str!("../../../external-sdk/go_worker.go.txt"),
    )
    .unwrap();
    fs::copy(&manifest, go.join("manifest.json")).unwrap();
    let go_binary = go.join("worker");
    success(
        Command::new("go")
            .args(["build", "-buildvcs=false", "-o"])
            .arg(&go_binary)
            .arg(".")
            .current_dir(&go)
            .env("GOTOOLCHAIN", "local")
            .env("GOWORK", "off")
            .env("CGO_ENABLED", "0")
            .output()
            .unwrap(),
    );
    for language in ["python", "javascript", "go"] {
        let sdk = if language == "go" {
            go_binary.clone()
        } else {
            repository.join("sdk").join(language)
        };
        success(
            Command::new(std::env::var_os("DEVER_SDK_PYTHON").unwrap_or_else(|| "python3".into()))
                .arg("-B")
                .arg(repository.join("test/external-sdk/check.py"))
                .arg(&manifest)
                .arg(sdk)
                .arg(language)
                .output()
                .unwrap(),
        );
    }
    let domain = root.join("module/demo/service");
    fs::create_dir(domain.join("bin")).unwrap();
    fs::copy(&go_binary, domain.join("bin/worker")).unwrap();
    write_source(
        domain.join("app/main.dever"),
        r#"type Attempt { Done(out: Int), error Failed(error: port.Error) }
flow start() (out: Int, name: Text?, tool: port.ToolName, rejected: Attempt)
| step | kind | do |
| reply | port | port.echo(42, "中文", []) |
| out | calc | reply.out |
| name | calc | reply.name |
| tool | port | port.tool(port.ToolName.Multiply, null, [port.ToolName.Add]) |
| rejected | port | result(port.fail()) |
"#,
    )
    .unwrap();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(
        root.join("config/setting.json"),
        r#"{"adapter":{"demo.service":{"setting":{"marker":"unused"}}}}"#,
    )
    .unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(
        &loaded,
        &program,
        "demo.service.app.start",
        Profile::Dev,
        None,
    )
    .unwrap();
    let binary = root.join("published");
    artifact.publish(&binary).unwrap();
    fs::remove_file(domain.join("bin/worker")).unwrap();
    fs::remove_file(go_binary).unwrap();
    let output = run(&binary);
    assert!(
        output.contains("42")
            && output.contains("中文")
            && output.contains("Multiply")
            && output.contains("business rejection"),
        "{output}"
    );
}

#[test]
#[ignore = "requires YYJSON_ROOT pointing to yyjson 0.12.0 sources"]
fn c_and_cpp_sdks_use_the_compilers_exact_port_manifest() {
    let (root, manifest) = sdk_contract("worker-c-sdk");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let library = PathBuf::from(std::env::var("YYJSON_ROOT").expect("YYJSON_ROOT"));
    let source = root.join("native");
    fs::create_dir(&source).unwrap();
    let contract = fs::read_to_string(&manifest).unwrap();
    fs::write(
        source.join("manifest.h"),
        serde_json::to_string(&contract).unwrap(),
    )
    .unwrap();
    fs::copy(
        repository.join("test/external-sdk/c_worker.c"),
        source.join("main.c"),
    )
    .unwrap();
    let mut objects = Vec::new();
    for (name, path) in [
        ("yyjson", library.join("src/yyjson.c")),
        ("wire", repository.join("sdk/c/wire.c")),
        ("ffi", repository.join("sdk/c/dever_ffi.c")),
    ] {
        let object = source.join(format!("{name}.o"));
        success(
            Command::new("cc")
                .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-c"])
                .arg(path)
                .arg("-I")
                .arg(library.join("src"))
                .arg("-I")
                .arg(repository.join("sdk/c"))
                .arg("-o")
                .arg(&object)
                .output()
                .unwrap(),
        );
        objects.push(object);
    }
    for (compiler, standard) in [("cc", "-std=c11"), ("c++", "-std=c++17")] {
        let binary = source.join(compiler);
        success(
            Command::new(compiler)
                .args([standard, "-Wall", "-Wextra", "-Werror"])
                .arg(source.join("main.c"))
                .args(&objects)
                .arg("-I")
                .arg(library.join("src"))
                .arg("-I")
                .arg(repository.join("sdk/c"))
                .arg("-o")
                .arg(&binary)
                .output()
                .unwrap(),
        );
        success(
            Command::new(std::env::var_os("DEVER_SDK_PYTHON").unwrap_or_else(|| "python3".into()))
                .arg("-B")
                .arg(repository.join("test/external-sdk/c_check.py"))
                .arg(&manifest)
                .arg(&binary)
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn worker_gpu_capability_passes_device_selection_without_inheriting_application_secrets() {
    for gpu in [false, true] {
        let root = project(
            &format!("worker-gpu-{gpu}"),
            "device() (out: Text?, secret: Text?)",
            if gpu {
                r#"external exec "bin/worker" {allow gpu}"#
            } else {
                r#"external exec "bin/worker" {}"#
            },
            "flow start() (out: Text?, secret: Text?)\n| step | kind | do |\n| device | port | port.device() |\n| out | calc | device.out |\n| secret | calc | device.secret |",
        );
        executable(&root.join("module/demo/service"));
        fs::write(
            root.join("module/demo/service/api.dever"),
            "cmd start = app.start",
        )
        .unwrap();
        let (loaded, program) = analyze(&root);
        let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
        let text = success(
            Command::new(&artifact.binary)
                .args(["demo.service.start", "{}"])
                .env("CUDA_VISIBLE_DEVICES", "7")
                .env("DEVER_TEST_SECRET", "private")
                .output()
                .unwrap(),
        );
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value["data"]["out"],
            if gpu {
                serde_json::json!("7")
            } else {
                serde_json::Value::Null
            }
        );
        assert!(value["data"]["secret"].is_null());
    }
}
