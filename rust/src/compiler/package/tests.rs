use super::*;
use std::{
    io::{BufRead, Write},
    process::{Child, Command, Stdio},
};

fn zip(entries: &[(&str, &str, u32)]) -> Vec<u8> {
    let mut process = Command::new("python3")
        .args([
            "-c",
            r#"
import io, json, sys, zipfile
out = io.BytesIO()
with zipfile.ZipFile(out, 'w', compression=zipfile.ZIP_DEFLATED) as archive:
    for path, text, mode in json.load(sys.stdin):
        entry = zipfile.ZipInfo(path)
        entry.create_system = 3
        entry.external_attr = mode << 16
        archive.writestr(entry, text, compress_type=zipfile.ZIP_DEFLATED)
sys.stdout.buffer.write(out.getvalue())
"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(entries).unwrap())
        .unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

#[test]
fn zip_rejects_duplicates_traversal_special_files_and_corruption() {
    let path = "module/demo/math/app/main.dever";
    for entries in [
        vec![(path, "one", 0o100644), (path, "two", 0o100644)],
        vec![("module/demo/../escape", "", 0o100644)],
        vec![("module/other/math/app/main.dever", "", 0o100644)],
        vec![(path, "", 0o120777)],
        vec![(path, "", 0o020600)],
        vec![(path, "", 0o010600)],
        vec![(path, "", 0o140600)],
        vec![("module/demo/math", "", 0o100644), (path, "", 0o100644)],
        vec![(path, "", 0o100644), ("module/demo/math", "", 0o100644)],
    ] {
        assert!(
            archive::files(&zip(&entries), "demo").is_err(),
            "{entries:?}"
        );
    }
    let mut bytes = zip(&[(path, "main() (out: Int) { out = 42 }", 0o100755)]);
    let files = archive::files(&bytes, "demo").unwrap();
    assert!(files[path].executable);
    let index = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    bytes[index + 16] ^= 1;
    assert!(
        archive::files(&bytes, "demo").is_err(),
        "CRC must be checked"
    );
    assert!(archive::files(&bytes[..bytes.len() - 12], "demo").is_err());
}

fn release(root: &Path, name: &str, version: &str, dependencies: serde_json::Value) -> Package {
    let manifest = serde_json::json!({"format":"dever-package-v1", "name":name, "version":version, "dependencies":dependencies}).to_string();
    let path = format!("module/{name}/math/app/main.dever");
    let bytes = zip(&[
        ("dever-package.json", &manifest, 0o100644),
        (&path, "main() (out: Int) { out = 42 }", 0o100644),
    ]);
    let directory = root.join(format!("v1/packages/{name}"));
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join(format!("{version}.zip")), &bytes).unwrap();
    let index = directory.join("index.json");
    let mut document = optional(&index)
        .unwrap()
        .map(|b| decode::<serde_json::Value>(&b).unwrap())
        .unwrap_or_else(
            || serde_json::json!({"format":"dever-package-index-v1", "name":name, "versions":[]}),
        );
    document["versions"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"version":version, "sha256":digest(&bytes), "bytes":bytes.len()}));
    fs::write(index, document.to_string()).unwrap();
    Package {
        name: name.into(),
        version: version.into(),
        sha256: digest(&bytes),
        bytes: bytes.len() as u64,
        manifest_sha256: digest(manifest.as_bytes()),
        dependencies: BTreeMap::new(),
    }
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}
fn registry(root: &Path) -> (Server, store::Registry) {
    let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("../test/fixtures/tls");
    let mut child = Command::new("python3").args(["-u", "-c", r#"
import functools, http.server, ssl, sys
class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args): pass
server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Handler, directory=sys.argv[1]))
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(sys.argv[2] + '/server.pem', sys.argv[2] + '/server-key.pem')
server.socket = context.wrap_socket(server.socket, server_side=True)
print(server.server_port, flush=True)
server.serve_forever()
"#]).arg(root).arg(&tls).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let mut registry = store::Registry::new(&format!("https://localhost:{}", port.trim())).unwrap();
    let ca = ureq::tls::Certificate::from_pem(&fs::read(tls.join("root.pem")).unwrap()).unwrap();
    registry.client = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs([ca].into())
                    .build(),
            )
            .build(),
    );
    (Server(child), registry)
}

fn config(registry: &str, roots: &[(&str, &str)]) -> config::Config {
    config::Config {
        before: Vec::new(),
        document: serde_json::json!({}),
        registry: registry.into(),
        roots: roots
            .iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect(),
    }
}

#[test]
fn https_solver_backtracks_and_keeps_failures_and_locked_closure() {
    let root = tempfile::tempdir().unwrap();
    let store = store::Store {
        root: root.path().join("cache"),
    };
    release(
        root.path(),
        "alpha",
        "1.0.0",
        serde_json::json!({"shared":"^1"}),
    );
    release(
        root.path(),
        "alpha",
        "2.0.0",
        serde_json::json!({"shared":"^2"}),
    );
    release(
        root.path(),
        "beta",
        "1.0.0",
        serde_json::json!({"shared":"^1"}),
    );
    release(root.path(), "shared", "1.0.0", serde_json::json!({}));
    release(root.path(), "shared", "2.0.0", serde_json::json!({}));
    let (_server, registry) = registry(root.path());
    let request = config(
        "https://registry.example",
        &[("alpha", "*"), ("beta", "^1")],
    );
    let lock = resolve::resolve(&request, &store, &registry).unwrap();
    config::validate(&lock, &request).unwrap();
    assert_eq!(
        lock.packages
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str()))
            .collect::<Vec<_>>(),
        [("alpha", "1.0.0"), ("beta", "1.0.0"), ("shared", "1.0.0")]
    );
    let selected = load::verified(root.path(), &lock, &store, |p| p.name == "alpha").unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].0.name, "alpha");
    let mut damaged = lock;
    damaged.packages.last_mut().unwrap().manifest_sha256.clear();
    assert_eq!(
        load::verified(root.path(), &damaged, &store, |p| p.name == "alpha")
            .err()
            .unwrap()
            .to_string(),
        "Package manifest digest differs from lock"
    );
    let impossible = config(&request.registry, &[("alpha", "^2"), ("beta", "^1")]);
    assert!(resolve::resolve(&impossible, &store, &registry).is_err());
    release(
        root.path(),
        "cycle_a",
        "1.0.0",
        serde_json::json!({"cycle_b":"*"}),
    );
    release(
        root.path(),
        "cycle_b",
        "1.0.0",
        serde_json::json!({"cycle_a":"*"}),
    );
    let cyclic = config(&request.registry, &[("cycle_a", "*")]);
    let lock = resolve::resolve(&cyclic, &store, &registry).unwrap();
    assert!(
        config::validate(&lock, &cyclic)
            .unwrap_err()
            .to_string()
            .contains("cycle")
    );
    let missing = config(&request.registry, &[("missing", "*")]);
    assert!(
        resolve::resolve(&missing, &store, &registry)
            .unwrap_err()
            .to_string()
            .contains("404")
    );
    assert!(registry.get("v1/packages/alpha/index.json", 2).is_err());
}

#[test]
fn cache_verifies_archive_content_modes_and_never_overwrites() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let store = store::Store {
        root: root.path().join("cache"),
    };
    let package = release(root.path(), "demo", "1.0.0", serde_json::json!({}));
    let bytes = fs::read(root.path().join("v1/packages/demo/1.0.0.zip")).unwrap();
    store.put(&bytes).unwrap();
    store.put(&bytes).unwrap();
    assert_eq!(store.get(&package).unwrap().unwrap(), bytes);
    let mut files = archive::files(&bytes, "demo").unwrap();
    archive::manifest(&mut files, "demo", "1.0.0").unwrap();
    files.insert(
        "module/demo/math/bin/tool".into(),
        File {
            bytes: b"asset".to_vec(),
            executable: true,
        },
    );
    let path = store.materialize(&package, &files).unwrap();
    let tool = path.join("module/demo/math/bin/tool");
    assert_eq!(
        fs::metadata(&tool).unwrap().permissions().mode() & 0o777,
        0o700
    );
    store.materialize(&package, &files).unwrap();
    fs::write(&tool, "changed").unwrap();
    assert!(store.materialize(&package, &files).is_err());
    assert_eq!(fs::read(&tool).unwrap(), b"changed");
    fs::write(store.root.join(&package.sha256), "corrupt").unwrap();
    assert!(store.get(&package).is_err());
    assert!(store.put(&bytes).is_err());
    assert!(store::publish_directory(files.iter().map(|(p, f)| (p.as_str(), f)), &path).is_err());
}

#[test]
fn publication_rolls_back_configuration_if_lock_cannot_be_published() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("config")).unwrap();
    let settings = root.path().join("config/setting.json");
    fs::write(
        &settings,
        r#"{"package":{"registry":"https://registry.example","use":[]},"business":42}"#,
    )
    .unwrap();
    let mut config = config::Config::read(root.path()).unwrap().unwrap();
    let before = fs::read(&settings).unwrap();
    config.select("add", &["alpha@^1".into()]).unwrap();
    let lock = Lock {
        external: BTreeMap::new(),
        format: "dever-lock-1".into(),
        registry: config.registry.clone(),
        roots: config.roots.clone(),
        packages: Vec::new(),
    };
    fs::create_dir(root.path().join("dever.lock")).unwrap();
    assert!(command::publish(root.path(), &config, &lock).is_err());
    assert_eq!(fs::read(&settings).unwrap(), before);
    fs::remove_dir(root.path().join("dever.lock")).unwrap();
    command::publish(root.path(), &config, &lock).unwrap();
    assert_eq!(
        decode::<serde_json::Value>(&fs::read(&settings).unwrap()).unwrap()["business"],
        42
    );
    assert_eq!(
        decode::<Lock>(&fs::read(root.path().join("dever.lock")).unwrap())
            .unwrap()
            .roots,
        config.roots
    );
}

#[test]
fn concurrent_projects_share_one_verified_extraction() {
    let root = tempfile::tempdir().unwrap();
    let store = store::Store {
        root: root.path().join("cache"),
    };
    let package = release(root.path(), "demo", "1.0.0", serde_json::json!({}));
    let bytes = fs::read(root.path().join("v1/packages/demo/1.0.0.zip")).unwrap();
    store.put(&bytes).unwrap();
    let mut files = archive::files(&bytes, "demo").unwrap();
    archive::manifest(&mut files, "demo", "1.0.0").unwrap();
    std::thread::scope(|scope| {
        let calls = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    store
                        .materialize(&package, &files)
                        .map_err(|e| e.to_string())
                })
            })
            .collect::<Vec<_>>();
        let expected = calls
            .into_iter()
            .map(|c| c.join().unwrap().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(expected.len(), 1);
    });
}
