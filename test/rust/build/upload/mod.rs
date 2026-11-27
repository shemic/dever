use super::*;
use std::{
    io::Write,
    net::TcpStream,
    time::{Duration, Instant},
};

fn project(name: &str) -> PathBuf {
    let root = directory(name);
    let domain = root.join("module/demo/files");
    fs::create_dir_all(domain.join("api/front")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("store")).unwrap();
    fs::write(
        domain.join("port.dever"),
        "save(file: Upload) (key: Uuid) fails dever.storage.PutResult",
    )
    .unwrap();
    fs::write(domain.join("adapter.dever"),"flow port.save(file: Upload) (key: Uuid)\n| step | kind | do |\n| key | flow | dever.storage.put(file) |").unwrap();
    write_source(
        domain.join("app/main.dever"),
        r#"
type Receipt { key: Uuid, filename: Text, size: Int, title: Text }
flow save(file: Upload, title: Text) (out: Receipt)
| step | kind | do |
| filename | calc | file.filename |
| size | calc | file.size |
| key | port | port.save(file) |
| out | calc | Receipt {key = key, filename = filename, size = size, title = title} |

flow discard(file: Upload) ()
| step | kind | do |
| - | calc | close(file) |

flow reject(file: Upload) ()
| step | kind | do |
| - | check | file.size == 0 else Conflict |
| - | calc | close(file) |

echo(value: Text) (out: Text) {out = value}
"#,
    )
    .unwrap();
    fs::write(domain.join("api/front/main.dever"),"public post save = app.save\npublic post discard = app.discard\npublic post reject = app.reject\npublic post echo = app.echo").unwrap();
    root
}
fn body(content: &str, extra: &str) -> String {
    format!(
        "--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"../hello.txt\"\r\nContent-Type: text/plain\r\n\r\n{content}\r\n{extra}--test--\r\n"
    )
}
const HEADER: &str = "Content-Type: multipart/form-data; boundary=test\r\n";
const TITLE: &str = "--test\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n中文\r\n";

#[test]
fn multipart_streams_to_storage_and_cleans_failed_discarded_and_disconnected_uploads() {
    let root = project("multipart-storage");
    success(cli(&["fmt", root.to_str().unwrap()]));
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let (path, port, mut settings) = api::config(&root);
    settings["sites"]["front"]["hosts"] = serde_json::json!(["localhost", "127.0.0.1"]);
    settings["http"]["limits"] = serde_json::json!({"header_bytes":16384,"body_bytes":16777216,"timeout_ms":2000,"connections":128,"http2":null});
    settings["http"]["upload"] =
        serde_json::json!({"directory":"../store","limits":{"file_bytes":64,"total_bytes":2048}});
    fs::write(&path, settings.to_string()).unwrap();
    let server = api::Server::start(&artifact.binary, &path, port);
    let (status, response) = server.call(
        "POST",
        "/demo/files/front/main/save",
        &body("hello", TITLE),
        HEADER,
    );
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["data"]["filename"], "../hello.txt");
    assert_eq!(response["data"]["size"], 5);
    assert_eq!(response["data"]["title"], "中文");
    let stored = root.join("store/global");
    let key = response["data"]["key"].as_str().unwrap();
    assert_eq!(fs::read(stored.join(key)).unwrap(), b"hello");
    for (route, payload, expected) in [
        ("discard", body("discard", ""), 200),
        ("reject", body("reject", ""), 409),
        ("save", body("bad", &format!("{TITLE}{TITLE}")), 400),
        ("save", body("bad", ""), 400),
        ("save", body(&"x".repeat(65), TITLE), 413),
        (
            "save",
            body(
                "bad",
                "--test\r\nContent-Disposition: form-data; name=\"unknown\"\r\n\r\nx\r\n",
            ),
            400,
        ),
    ] {
        let (status, response) = server.call(
            "POST",
            &format!("/demo/files/front/main/{route}"),
            &payload,
            HEADER,
        );
        assert_eq!(status, expected, "{route}: {response}");
        assert_eq!(
            fs::read_dir(&stored).unwrap().count(),
            1,
            "temporary file leaked"
        );
    }
    assert_eq!(
        server
            .call(
                "POST",
                "/demo/files/front/main/echo",
                r#"{"value":"json still works"}"#,
                "Content-Type: application/json\r\n"
            )
            .1["data"],
        "json still works"
    );
    for (route, payload, content_type) in [
        (
            "discard",
            body("trailer", ""),
            "multipart/form-data; boundary=test",
        ),
        (
            "echo",
            r#"{"value":"trailer"}"#.to_owned(),
            "application/json",
        ),
    ] {
        use std::io::{BufRead, BufReader};
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream,"POST /demo/files/front/main/{route} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{payload}\r\n0\r\nX-Budget: {}\r\n\r\n",payload.len(),"x".repeat(17000)).unwrap();
        let mut status = String::new();
        BufReader::new(stream).read_line(&mut status).unwrap();
        assert!(
            status.contains("400"),
            "oversized trailer accepted: {status}"
        );
        assert_eq!(fs::read_dir(&stored).unwrap().count(), 1);
    }
    assert_eq!(
        server
            .call(
                "POST",
                "/demo/files/front/main/discard",
                &(body("data", "") + &"x".repeat(2048)),
                HEADER
            )
            .0,
        413
    );
    assert_eq!(
        fs::read_dir(&stored).unwrap().count(),
        1,
        "oversized epilogue leaked file"
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream,"POST /demo/files/front/main/save HTTP/1.1\r\nHost: localhost\r\n{HEADER}Content-Length: 9999\r\n\r\n--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"partial.txt\"\r\n\r\npartial").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    drop(stream);
    let until = Instant::now() + Duration::from_secs(5);
    while fs::read_dir(&stored).unwrap().count() != 1 {
        assert!(Instant::now() < until, "disconnected upload leaked");
        std::thread::sleep(Duration::from_millis(10));
    }
    {
        use std::io::{BufRead, BufReader};
        let mut waiting = TcpStream::connect(("127.0.0.1", port)).unwrap();
        waiting
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(waiting,"POST /demo/files/front/main/discard HTTP/1.1\r\nHost: localhost\r\n{HEADER}Content-Length: 9999\r\n\r\n--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"timeout.txt\"\r\n\r\npartial").unwrap();
        let mut status = String::new();
        BufReader::new(waiting).read_line(&mut status).unwrap();
        assert!(status.contains("504"), "{status}");
        assert_eq!(
            fs::read_dir(&stored).unwrap().count(),
            1,
            "timed-out upload leaked"
        );
    }
    success(cli(&[
        "client",
        root.to_str().unwrap(),
        "--output",
        root.join("client.ts").to_str().unwrap(),
    ]));
    fs::write(root.join("client.mjs"),r#"
import assert from 'node:assert/strict';
import {createClient} from './client.ts';
const client=createClient(process.argv[2]);
const value=await client['POST /demo/files/front/main/save']({file:new File(['from browser'],'client.txt'),title:'typed upload'});
assert.equal(value.filename,'client.txt');assert.equal(value.size,12);assert.equal(value.title,'typed upload');
console.log(value.key);
"#).unwrap();
    let key = success(
        Command::new("node")
            .arg(root.join("client.mjs"))
            .arg(format!("http://127.0.0.1:{port}"))
            .output()
            .unwrap(),
    );
    assert_eq!(fs::read(stored.join(key.trim())).unwrap(), b"from browser");
    server.stop();
}

#[test]
fn upload_rejects_alias_reuse_escape_and_non_post_entry() {
    let root = project("multipart-contracts");
    let domain = root.join("module/demo/files");
    for source in [
        "flow save(file: Upload) ()\n| step | kind | do |\n| - | calc | close(file) |\n| - | calc | close(file) |",
        "flow save(file: Upload) ()\n| step | kind | do |\n| alias | calc | file |\n| - | calc | close(alias) |",
        "save(file: Upload) (out: Int) {out = file.size}",
        "type Box {file: Upload}\nsave(file: Box) () {}",
        "save(file: Upload?) () {}",
        "flow save(file: Upload) (key: Uuid)\n| step | kind | do |\n| key | flow | dever.storage.put(file) |",
    ] {
        write_source(domain.join("app/main.dever"), source).unwrap();
        fs::write(
            domain.join("api/front/main.dever"),
            "public post save = app.save",
        )
        .unwrap();
        let project = Project::load(&root).unwrap();
        assert!(project.diagnostics.is_empty(), "{source}");
        assert!(
            program::check(&project.declarations, &project.modules).is_err(),
            "{source}"
        );
    }
    write_source(
        domain.join("app/main.dever"),
        "flow save(file: Upload) ()\n| step | kind | do |\n| - | calc | close(file) |",
    )
    .unwrap();
    for entry in [
        "public get save = app.save",
        "cmd save = app.save",
        "public put save = app.save",
    ] {
        fs::write(domain.join("api/front/main.dever"), entry).unwrap();
        let project = Project::load(&root).unwrap();
        assert!(
            program::check(&project.declarations, &project.modules).is_err(),
            "{entry}"
        );
    }
}

pub(super) fn tenant_setup(root: &Path) {
    use std::io::Write;
    let domain = root.join("module/demo/service");
    fs::create_dir(root.join("upload-store")).unwrap();
    let mut app = fs::OpenOptions::new()
        .append(true)
        .open(domain.join("app/main.dever"))
        .unwrap();
    writeln!(app,"\nflow upload(file:Upload) (key:Uuid)\n| step | kind | do |\n| key | port | port.store(file) |").unwrap();
    let mut api = fs::OpenOptions::new()
        .append(true)
        .open(domain.join("api/front/main.dever"))
        .unwrap();
    writeln!(api, "\npost upload = app.upload").unwrap();
    fs::write(
        domain.join("port.dever"),
        "store(file:Upload) (key:Uuid) fails dever.storage.PutResult",
    )
    .unwrap();
    fs::write(domain.join("adapter.dever"),"flow port.store(file:Upload) (key:Uuid)\n| step | kind | do |\n| key | flow | dever.storage.put(file) |").unwrap();
}

pub(super) fn unauthorized(port: u16, root: &Path) {
    use std::io::{BufRead, BufReader};
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(stream,"POST /demo/service/front/main/upload HTTP/1.1\r\nHost: localhost\r\nContent-Type: multipart/form-data; boundary=test\r\nContent-Length: 10000\r\n\r\n").unwrap();
    let mut status = String::new();
    BufReader::new(stream).read_line(&mut status).unwrap();
    assert!(status.contains("401"), "{status}");
    assert_eq!(
        fs::read_dir(root.join("upload-store")).unwrap().count(),
        0,
        "unauthorized body created files"
    );
}

pub(super) fn tenant_isolation(server: &api::Server, root: &Path, first: &str, second: &str) {
    let route = "/demo/service/front/main/upload";
    for (id, headers, content) in [(1, first, "first tenant"), (2, second, "second tenant")] {
        let headers = headers.replace("Content-Type: application/json\r\n", HEADER);
        let (status, response) = server.call("POST", route, &body(content, ""), &headers);
        assert_eq!(status, 200, "{response}");
        let key = response["data"].as_str().unwrap();
        assert_eq!(
            fs::read(root.join(format!("upload-store/tenant/{id}/{key}"))).unwrap(),
            content.as_bytes()
        );
        assert!(
            !root
                .join(format!("upload-store/tenant/{}/{key}", 3 - id))
                .exists()
        );
    }
    assert!(!root.join("upload-store/global").exists());
}

#[test]
fn cmd_stores_generated_bytes_without_http_and_rolls_back_rejected_input() {
    let root = directory("transaction-stored-bytes");
    let domain = root.join("module/demo/files");
    write_source(domain.join("api/files.dv"), "cmd store = app.store").unwrap();
    write_source(
        domain.join("flow/files.dv"),
        r#"transaction flow store(encoded: Text, accept: Bool) (key: Uuid) {
  body = dever.bytes.fromBase64(encoded)
  key = dever.storage.putBytes(body)
  check accept else Conflict
}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("files")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    let config = root.join("config/setting.json");
    write_source(&config, r#"{"http":{"upload":{"directory":"../files","limits":{"file_bytes":4}}},"database":{"default":{"type":"sqlite","path":"data/test.db"}}}"#).unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let run = |args: &[&str]| {
        Command::new(&artifact.binary)
            .arg("--config")
            .arg(&config)
            .args(args)
            .output()
            .unwrap()
    };
    success(run(&["migrate"]));
    let value: serde_json::Value = serde_json::from_str(&success(run(&[
        "demo.files.store",
        r#"{"encoded":"AP9h","accept":true}"#,
    ])))
    .unwrap();
    let files = root.join("files/global");
    assert_eq!(
        fs::read(files.join(value["data"].as_str().unwrap())).unwrap(),
        [0, 255, 97]
    );
    for payload in [
        r#"{"encoded":"AQ==","accept":false}"#,
        r#"{"encoded":"***","accept":true}"#,
        r#"{"encoded":"MTIzNDU=","accept":true}"#,
    ] {
        assert!(!run(&["demo.files.store", payload]).status.success());
        assert_eq!(fs::read_dir(&files).unwrap().count(), 1);
    }
}

#[test]
fn project_and_test_can_both_store_bytes() {
    let root = tempfile::tempdir().unwrap();
    write_source(
        root.path().join("module/demo/files/flow/files.dv"),
        r#"transaction flow store(body: Bytes) (key: Uuid) {
  key = dever.storage.putBytes(body)
}"#,
    )
    .unwrap();
    write_source(
        root.path().join("test/demo/files/save.dv"),
        r#"type Attempt { Stored(key: Uuid), error Rejected(cause: dever.storage.PutResult) }

rule rejected(value: Attempt) (out: Bool) recover("验证事务外写入被拒绝") value {
  Stored(key) => false
  Rejected(cause) => true
}

flow save() () {
  body = dever.bytes.fromBase64("AQ==")
  key = app.store(body)
  second = app.store(body)
  assert(key != second)
  attempt: Attempt = result(dever.storage.putBytes(body))
  assert(rejected(attempt))
}"#,
    )
    .unwrap();
    let path = root.path().to_str().unwrap();
    success(cli(&["fmt", path]));
    assert!(success(cli(&["test", path])).contains("PASS demo.files.save"));
}
