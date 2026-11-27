use super::*;

#[test]
fn native_install_rejects_shared_source_and_directory_conflicts_before_preparation() {
    for same_entry in [true, false] {
        let root = project(
            &format!("native-conflict-{same_entry}"),
            "render(source: Text) (html: Text)",
            "external npm \"javascript/render.mjs\" { lib \"marked@15.0.12\" }",
            "flow start() (out: Text)\n| step | kind | do |\n| out | port | port.render(\"hello\") |",
        );
        let domain = root.join("module/demo/service");
        fs::create_dir(domain.join("javascript")).unwrap();
        fs::create_dir(domain.join("adapter")).unwrap();
        fs::rename(
            domain.join("adapter.dever"),
            domain.join("adapter/first.dever"),
        )
        .unwrap();
        let second = if same_entry {
            "render.mjs"
        } else {
            "second.mjs"
        };
        fs::write(
            domain.join("adapter/second.dever"),
            format!("external npm \"javascript/{second}\" {{ lib \"marked@14.0.0\" }}"),
        )
        .unwrap();
        fs::write(domain.join("javascript/render.mjs"), "").unwrap();
        fs::write(domain.join("javascript").join(second), "").unwrap();
        let output = cli(&["lib", "install", root.to_str().unwrap()]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("different dependencies"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!root.join("dever.lock").exists());
        assert!(!domain.join("javascript/package.json").exists());
    }
}

#[test]
fn native_go_keeps_port_contracts_and_formats_dependencies_without_preparing_tools() {
    let root = project(
        "go-contract",
        "render(source: Text) (html: Text)",
        "external go \"go/render.go\" { lib \"github.com/yuin/goldmark@v1.7.8\"
allow file }",
        "flow start() (out: Text)\n| step | kind | do |\n| out | port | port.render(\"hello\") |",
    );
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["check", root.to_str().unwrap()]));
    let text = fs::read_to_string(root.join("module/demo/service/adapter.dever")).unwrap();
    assert!(
        text.contains("external go") && text.contains("lib \"github.com/yuin/goldmark@v1.7.8\"")
    );
    assert!(!root.join("dever.lock").exists());
    let index: serde_json::Value = serde_json::from_str(&success(cli(&[
        "inspect",
        root.to_str().unwrap(),
        "--json",
    ])))
    .unwrap();
    assert_eq!(index["worker_contracts"][0]["ecosystem"], "go");
    let adapter = root.join("module/demo/service/adapter.dever");
    for body in [
        "file \"../private\"",
        "file \"/private\"",
        "file \"helper.go\"\nfile \"helper.go\"",
    ] {
        fs::write(
            &adapter,
            format!("external go \"go/render.go\" {{ {body} }}"),
        )
        .unwrap();
        assert!(!cli(&["check", root.to_str().unwrap()]).status.success());
    }
}

#[test]
#[ignore = "downloads checksum-pinned official Node/npm and a real package through lib install"]
fn npm_native_lock_bundles_node_and_packages_and_cleans_runtime_files() {
    let root = project(
        "npm-native",
        "render(source: Text) (html: Text)",
        "external npm \"javascript/render.mjs\" { lib \"marked@15.0.12\"\nfile \"helper.mjs\"\nfile \"message.txt\"\nallow process }",
        "flow start() (html: Text)\n| step | kind | do |\n| html | port | port.render(\"# Hello\") |",
    );
    let domain = root.join("module/demo/service");
    let source = domain.join("javascript");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("render.mjs"), "import {renderText} from './helper.mjs'; import {spawnSync} from 'node:child_process'; export async function render(payload) { const child=spawnSync(process.execPath,['-e','process.stdout.write(String(21*2))']); if(child.status!==0 || String(child.stdout)!=='42') throw new Error(String(child.stderr)); return {html:renderText(payload.source)}; }").unwrap();
    fs::write(source.join("helper.mjs"), "import {marked} from 'marked'; import {readFileSync,existsSync} from 'node:fs'; export function renderText(value) { if(existsSync(new URL('./.env',import.meta.url))) throw new Error('undeclared secret copied'); return marked(value+readFileSync(new URL('./message.txt',import.meta.url),'utf8')); }").unwrap();
    fs::write(source.join("message.txt"), "").unwrap();
    fs::write(source.join(".env"), "not a runtime resource").unwrap();
    fs::write(domain.join("api.dever"), "cmd start = app.start").unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["check", root.to_str().unwrap()]));
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    let lock = fs::read(source.join("package-lock.json")).unwrap();
    assert!(String::from_utf8_lossy(&lock).contains("sha512-"));
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    assert_eq!(fs::read(source.join("package-lock.json")).unwrap(), lock);
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let output = root.join("published");
    artifact.publish(&output).unwrap();
    fs::remove_dir_all(&source).unwrap();
    let resources = root.join("runtime-resources");
    fs::create_dir(&resources).unwrap();
    let result = success(
        Command::new(output)
            .args(["demo.service.start", "{}"])
            .env("PATH", "")
            .env("TMPDIR", &resources)
            .output()
            .unwrap(),
    );
    let value: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(value["data"], "<h1>Hello</h1>\n");
    assert_eq!(fs::read_dir(&resources).unwrap().count(), 0);
}

#[test]
#[ignore = "downloads checksum-pinned uv, managed Python and real packages through lib install"]
fn python_native_lock_bundles_python_standard_library_extensions_and_packages() {
    let root = project(
        "pip-native",
        "render(source: Text) (html: Text)",
        "external pip \"python/render.py\" { lib \"Markdown@3.8.2\"\nfile \"helper.py\"\nfile \"message.txt\"\nallow process }",
        "flow start() (html: Text)\n| step | kind | do |\n| html | port | port.render(\"# Hello\") |",
    );
    let domain = root.join("module/demo/service");
    let source = domain.join("python");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("render.py"), "import ssl, sqlite3, subprocess, sys\nfrom helper import render_text\nasync def render(payload, setting):\n    child=subprocess.run([sys.executable,'-c','import ssl,sqlite3;print(21*2)'],check=True,capture_output=True,text=True)\n    assert child.stdout.strip()=='42'\n    return {'html':render_text(payload['source'])}\n").unwrap();
    fs::write(source.join("helper.py"), "from pathlib import Path\nimport markdown\ndef render_text(value):\n    assert not Path(__file__).with_name('.env').exists()\n    return markdown.markdown(value + Path(__file__).with_name('message.txt').read_text())\n").unwrap();
    fs::write(source.join("message.txt"), "").unwrap();
    fs::write(source.join(".env"), "not a runtime resource").unwrap();
    fs::write(domain.join("api.dever"), "cmd start = app.start").unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    success(cli(&["check", root.to_str().unwrap()]));
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    let lock = fs::read(source.join("uv.lock")).unwrap();
    assert!(String::from_utf8_lossy(&lock).contains("sha256:"));
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    assert_eq!(fs::read(source.join("uv.lock")).unwrap(), lock);
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let output = root.join("published");
    artifact.publish(&output).unwrap();
    fs::remove_dir_all(&source).unwrap();
    let resources = root.join("runtime-resources");
    fs::create_dir(&resources).unwrap();
    let result = success(
        Command::new(&output)
            .args(["demo.service.start", "{}"])
            .env("PATH", "")
            .env("PYTHONPATH", "/does-not-exist")
            .env("TMPDIR", &resources)
            .output()
            .unwrap(),
    );
    let value: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(value["data"], "<h1>Hello</h1>");
    assert_eq!(fs::read_dir(&resources).unwrap().count(), 0);
}

#[test]
#[ignore = "downloads checksum-pinned official Go and a real module through lib install"]
fn go_native_lock_offline_build_and_generated_worker_run_without_source_or_system_go() {
    let root = project(
        "go-native",
        "render(source: Text) (html: Text)",
        "external go \"go/render.go\" { lib \"github.com/yuin/goldmark@v1.7.8\"\nfile \"helper.go\"\nfile \"message.txt\" }",
        "flow start() (html: Text)\n| step | kind | do |\n| html | port | port.render(\"# Hello\") |",
    );
    let domain = root.join("module/demo/service");
    let source = domain.join("go");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("render.go"), r#"package main
import ("context"; "bytes"; "github.com/yuin/goldmark")
func Render(ctx context.Context, payload any, setting any) (any,error) {
 var out bytes.Buffer
 if err:=goldmark.Convert([]byte(payload.(map[string]any)["source"].(string)+suffix), &out); err!=nil { return nil,err }
 return map[string]any{"html":out.String()},nil
}
"#).unwrap();
    fs::write(
        source.join("helper.go"),
        "package main\nimport _ \"embed\"\n//go:embed message.txt\nvar suffix string\n",
    )
    .unwrap();
    fs::write(source.join("message.txt"), "").unwrap();
    fs::write(domain.join("api.dever"), "cmd start = app.start").unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    let (loaded, program) = analyze(&root);
    assert!(
        build::build(&loaded, &program, "main", Profile::Dev, None)
            .err()
            .unwrap()
            .to_string()
            .contains("not locked")
    );
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    let lock = fs::read(root.join("dever.lock")).unwrap();
    let native_mod = fs::read(source.join("go.mod")).unwrap();
    let native_sum = fs::read(source.join("go.sum")).unwrap();
    assert!(String::from_utf8_lossy(&native_sum).contains("github.com/yuin/goldmark v1.7.8 h1:"));
    assert!(!String::from_utf8_lossy(&native_mod).contains("dever/component"));
    success(cli(&["lib", "install", root.to_str().unwrap()]));
    assert_eq!(fs::read(root.join("dever.lock")).unwrap(), lock);
    let (loaded, program) = analyze(&root);
    fs::write(source.join("go.sum"), b"tampered").unwrap();
    assert!(
        build::build(&loaded, &program, "main", Profile::Dev, None)
            .err()
            .unwrap()
            .to_string()
            .contains("digest mismatch")
    );
    fs::write(source.join("go.sum"), &native_sum).unwrap();
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    assert_eq!(fs::read(source.join("go.mod")).unwrap(), native_mod);
    assert_eq!(fs::read(source.join("go.sum")).unwrap(), native_sum);
    let output = root.join("published");
    artifact.publish(&output).unwrap();
    fs::remove_dir_all(&source).unwrap();
    let value: serde_json::Value = serde_json::from_str(&success(
        Command::new(&output)
            .args(["demo.service.start", "{}"])
            .env("PATH", "")
            .output()
            .unwrap(),
    ))
    .unwrap();
    assert_eq!(value["data"], "<h1>Hello</h1>\n");
}
