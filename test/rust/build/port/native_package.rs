use super::*;

#[test]
#[ignore = "uses the checksum-pinned official Go toolchain prepared by lib install"]
fn package_native_lock_is_restored_without_mutating_cached_sources() {
    let author = project(
        "native-package-author",
        "render(source: Text) (html: Text)",
        "external go \"go/render.go\" {}",
        "flow start() (html: Text)\n| step | kind | do |\n| html | port | port.render(\"packaged\") |",
    );
    let directory = author.join("module/demo/service/go");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("render.go"),
        r#"package main
import "context"
func Render(ctx context.Context, payload any, setting any) (any,error) {
 return map[string]any{"html":payload.(map[string]any)["source"]},nil
}
"#,
    )
    .unwrap();
    success(cli(&["lib", "install", author.to_str().unwrap()]));
    let consumer = super::super::directory("native-package-consumer");
    let home = std::env::var_os("DEVER_HOME").expect("native tests require DEVER_HOME");
    let output = Command::new("python3").args(["-c", r#"
import hashlib, io, json, pathlib, sys, zipfile
author, root, home = map(pathlib.Path, sys.argv[1:])
manifest = json.dumps(dict(format='dever-package-v1', name='demo', version='1.0.0', dependencies={}))
archive = io.BytesIO()
with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED) as z:
    z.writestr('dever-package.json', manifest)
    for path in sorted((author/'module').rglob('*')):
        if path.is_file(): z.write(path, path.relative_to(author))
raw = archive.getvalue()
digest = hashlib.sha256(raw).hexdigest()
(home/'packages').mkdir(exist_ok=True)
(home/'packages'/digest).write_bytes(raw)
(root/'module/client/start/app').mkdir(parents=True)
(root/'module/client/start/app/main.dever').write_text('flow start() (out: Text)\n| step | kind | do |\n| out | flow | demo.service.start() |')
(root/'config').mkdir()
registry = 'https://registry.invalid'
(root/'config/setting.json').write_text(json.dumps({'package':{'registry':registry,'use':['demo@1.0.0']}}))
(root/'dever.lock').write_text(json.dumps(dict(format='dever-lock-1',registry=registry,roots={'demo':'1.0.0'},packages=[dict(name='demo',version='1.0.0',sha256=digest,bytes=len(raw),manifest_sha256=hashlib.sha256(manifest.encode()).hexdigest(),dependencies={})])))
print(digest)
"#]).arg(&author).arg(&consumer).arg(&home).output().unwrap();
    let digest = success(output).trim().to_owned();
    success(cli(&["fmt", consumer.to_str().unwrap()]));
    let cached = PathBuf::from(home)
        .join("packages")
        .join(format!("{digest}.unpacked"));
    success(cli(&["lib", "install", consumer.to_str().unwrap()]));
    let lock = fs::read(consumer.join("dever.lock")).unwrap();
    let manifest = fs::read(cached.join("module/demo/service/go/go.mod")).unwrap();
    assert_eq!(manifest, fs::read(directory.join("go.mod")).unwrap());
    assert_eq!(
        success(cli(&[
            "run",
            consumer.to_str().unwrap(),
            "--entry",
            "client.start.app.start"
        ]))
        .trim(),
        "\"packaged\""
    );
    success(cli(&["lib", "install", consumer.to_str().unwrap()]));
    assert_eq!(fs::read(consumer.join("dever.lock")).unwrap(), lock);
    assert_eq!(
        fs::read(cached.join("module/demo/service/go/go.mod")).unwrap(),
        manifest
    );
    success(cli(&["package", "doctor", consumer.to_str().unwrap()]));
}
