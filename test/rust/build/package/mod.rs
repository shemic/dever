use super::*;
use std::io::Write;

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    digest: String,
}
impl Fixture {
    fn new(name: &str) -> Self {
        let base = directory(name);
        let root = base.join("project");
        let home = base.join("home");
        fs::create_dir_all(root.join("module/demo/main")).unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(&home).unwrap();
        write_source(
            root.join("module/demo/main/app/main.dever"),
            "start() (value: Int) { value = toolkit.math.answer() }",
        )
        .unwrap();
        let output = Command::new("python3").args(["-c", r#"
import hashlib, io, json, pathlib, sys, zipfile
root, home = map(pathlib.Path, sys.argv[1:])
manifest = json.dumps(dict(format='dever-package-v1', name='toolkit', version='1.0.0', dependencies={}))
archive = io.BytesIO()
with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED) as z:
    z.writestr('dever-package.json', manifest)
    z.writestr('module/toolkit/math/app/main.dever', 'answer() (value: Int) { value = 42 }')
    z.writestr('module/toolkit/math/doc/answer.md', '## toolkit.math.app.answer\n\nThe answer.\n')
    z.writestr('module/toolkit/front/dist/theme/main.txt', 'theme asset')
    z.writestr('module/toolkit/front/dist/theme/example.dever', 'not compiler input')
    z.writestr('module/toolkit/front/src/theme/main.txt', 'unbuilt theme')
    z.writestr('module/toolkit/front/build', '#!/bin/sh\nexit 7\n')
raw = archive.getvalue()
sha = hashlib.sha256(raw).hexdigest()
cache = home / '.dever/packages'
cache.mkdir(parents=True, exist_ok=True)
(cache / sha).write_bytes(raw)
registry = 'https://registry.invalid'
(root/'config/setting.json').write_text(json.dumps({'package': {'registry': registry, 'use':['toolkit@^1']}}))
(root/'dever.lock').write_text(json.dumps(dict(format='dever-lock-1', registry=registry, roots={'toolkit':'^1'}, packages=[dict(name='toolkit',version='1.0.0',sha256=sha,bytes=len(raw),manifest_sha256=hashlib.sha256(manifest.encode()).hexdigest(),dependencies={})])))
print(sha)
"#]).arg(&root).arg(&home).output().unwrap();
        let digest = success(output).trim().to_owned();
        Self { root, home, digest }
    }
    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dever"))
            .env("DEVER_HOME", self.home.join(".dever"))
            .args(args)
            .output()
            .unwrap()
    }
    fn root(&self) -> &str {
        self.root.to_str().unwrap()
    }
    fn archive(&self) -> PathBuf {
        self.home.join(".dever/packages").join(&self.digest)
    }
}

#[test]
fn locked_package_front_is_served_from_the_binary_after_cache_is_removed() {
    let fixture = Fixture::new("package-web");
    let local = fixture.root.join("module/demo/front/src");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("index.html"), "local frontend").unwrap();
    let (config, port, mut settings) = super::api::config(&fixture.root);
    let old: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    settings["package"] = old["package"].clone();
    settings["sites"]["front"]["front"] = serde_json::json!({"component":"toolkit","path":"/"});
    fs::write(&config, settings.to_string()).unwrap();
    success(fixture.command(&["fmt", fixture.root()]));
    let binary = fixture.root.parent().unwrap().join("site");
    success(fixture.command(&[
        "build",
        fixture.root(),
        "--profile",
        "dev",
        "--output",
        binary.to_str().unwrap(),
    ]));
    fs::rename(
        fixture.home.join(".dever/packages"),
        fixture.home.join("removed-packages"),
    )
    .unwrap();
    let server = super::api::Server::start(&binary, &config, port);
    let (status, body, _) = server.raw_response("GET", "/theme/main.txt", "", "");
    assert_eq!(status, 200);
    assert_eq!(body, "theme asset");
    let (status, _, _) = server.raw_response("GET", "/", "", "");
    assert_eq!(status, 404, "unselected local component must not be hosted");
    server.stop();
}

#[test]
fn package_offline_cli_build_navigation_and_export() {
    let fixture = Fixture::new("package-cli");
    success(fixture.command(&["fmt", fixture.root()]));
    success(fixture.command(&["check", fixture.root()]));
    assert_eq!(
        success(fixture.command(&["package", "list", fixture.root()])).trim(),
        "toolkit@1.0.0"
    );
    success(fixture.command(&["lib", "install", fixture.root()]));
    let index: serde_json::Value = serde_json::from_str(&success(fixture.command(&[
        "inspect",
        fixture.root(),
        "--json",
    ])))
    .unwrap();
    assert!(
        index["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "toolkit.math.app.answer")
    );
    assert!(
        index["documentation"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["symbol"] == "toolkit.math.app.answer")
    );
    success(fixture.command(&["inspect", fixture.root(), "--links"]));
    assert!(!fixture.root.join("module/toolkit").exists());
    let cached = fixture
        .archive()
        .with_file_name(format!("{}.unpacked", fixture.digest))
        .join("module/toolkit/math/app/main.dever");
    assert_eq!(
        fs::read_to_string(&cached).unwrap(),
        "answer() (value: Int) { value = 42 }"
    );
    assert_eq!(
        success(fixture.command(&["run", fixture.root(), "--entry", "demo.main.app.start"])).trim(),
        "42"
    );
    let output = fixture.root.parent().unwrap().join("exported");
    let args = [
        "package",
        "export",
        fixture.root(),
        "toolkit",
        "front/dist/theme",
        "--output",
        output.to_str().unwrap(),
    ];
    let report: serde_json::Value = serde_json::from_str(&success(fixture.command(&args))).unwrap();
    assert_eq!(report["package"], "toolkit");
    assert_eq!(report["files"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read(output.join("main.txt")).unwrap(), b"theme asset");
    assert!(!fixture.command(&args).status.success());
    assert_eq!(fs::read(output.join("main.txt")).unwrap(), b"theme asset");
}

#[test]
fn package_application_runs_without_local_module_directory() {
    let fixture = Fixture::new("package-only");
    fs::remove_dir_all(fixture.root.join("module")).unwrap();
    let path = fixture.root();
    assert_eq!(
        success(fixture.command(&["package", "list", path])).trim(),
        "toolkit@1.0.0"
    );
    success(fixture.command(&["package", "doctor", path]));
    success(fixture.command(&["check", path]));
    success(fixture.command(&["inspect", path, "--links", "--check"]));
    let entry = "toolkit.math.app.answer";
    assert_eq!(
        success(fixture.command(&["run", path, "--entry", entry])).trim(),
        "42"
    );
    let output = fixture.root.join("app");
    success(fixture.command(&[
        "build",
        path,
        "--entry",
        entry,
        "--profile",
        "dev",
        "--output",
        output.to_str().unwrap(),
    ]));
    assert_eq!(run(&output), "42");
    assert!(!fixture.root.join("module").exists());

    fs::remove_file(fixture.root.join("dever.lock")).unwrap();
    assert!(!fixture.command(&["check", path]).status.success());
}

#[test]
fn package_mutation_preserves_failures_and_remove_is_offline() {
    let fixture = Fixture::new("package-mutation");
    let settings = fixture.root.join("config/setting.json");
    let lock = fixture.root.join("dever.lock");
    let before = (fs::read(&settings).unwrap(), fs::read(&lock).unwrap());
    for args in [
        vec!["package", "add", fixture.root(), "../bad@*"],
        vec!["package", "update", fixture.root(), "absent"],
        vec!["package", "remove", fixture.root(), "absent"],
        vec!["package", "add", fixture.root(), "other@^1"],
    ] {
        assert!(!fixture.command(&args).status.success());
        assert_eq!(
            (fs::read(&settings).unwrap(), fs::read(&lock).unwrap()),
            before
        );
    }
    success(fixture.command(&["package", "remove", fixture.root(), "toolkit"]));
    let removed: serde_json::Value = serde_json::from_slice(&fs::read(&lock).unwrap()).unwrap();
    assert_eq!(removed["packages"], serde_json::json!([]));
    success(fixture.command(&["package", "doctor", fixture.root()]));
    assert!(
        fixture.archive().exists(),
        "remove must not delete shared cached archives"
    );
}

#[test]
fn package_rejects_stale_locks_local_conflicts_and_corrupt_cache() {
    let fixture = Fixture::new("package-integrity");
    let lock = fixture.root.join("dever.lock");
    let bytes = fs::read(&lock).unwrap();
    let mut altered: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    altered["registry"] = "https://another.invalid".into();
    fs::write(&lock, altered.to_string()).unwrap();
    assert!(!fixture.command(&["check", fixture.root()]).status.success());
    fs::write(&lock, &bytes).unwrap();
    let conflict = fixture.root.join("module/toolkit");
    fs::create_dir(&conflict).unwrap();
    assert!(!fixture.command(&["check", fixture.root()]).status.success());
    fs::remove_dir(conflict).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(fixture.archive())
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    let output = fixture.command(&["package", "doctor", fixture.root()]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("SHA-256")
    );
}
