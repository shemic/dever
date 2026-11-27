//! 运维 CMD 直接运行真实产物，核对其选择的物理库以及 System Job 归属。
use super::*;
use std::io::Write;

pub(super) fn add(domain: &Path) {
    let mut app = fs::OpenOptions::new()
        .append(true)
        .open(domain.join("app/main.dever"))
        .unwrap();
    app.write_all(
        br#"
flow queueReport(title:Text) (out:Id)
| step | kind | do |
| out | calc | enqueue(job.report,Payload {title=title},title) |
flow globalCount() (out:Int)
| step | kind | do |
| out | data | data.user.count() |
"#,
    )
    .unwrap();
    fs::write(domain.join("api.dever"), "cmd write = app.create\ncmd list = app.page\ncmd queueReport = app.queueReport\ncmd globalCount = app.globalCount\njob report(input:app.Payload) retry(1) timeout(1000) = app.save\n").unwrap();
}

pub(super) fn exercise(root: &Path, binary: &Path, settings: &Path, port: u16) {
    let command = |arguments: &[&str]| {
        Command::new(binary)
            .arg("--config")
            .arg(settings)
            .args(arguments)
            .output()
            .unwrap()
    };
    let list = "demo.service.list";
    let write = "demo.service.write";
    let first = r#"{"title":"cmd-one","accept":true}"#;
    let second = r#"{"title":"cmd-two","accept":true}"#;
    let output = command(&[write, first]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires --tenant"));
    assert!(!command(&["--tenant", "0", write, first]).status.success());
    assert!(!command(&["--tenant", "99", write, first]).status.success());
    assert_eq!(data(command(&["demo.service.globalCount", "{}"])), 1);

    success(command(&["--tenant", "1", write, first]));
    success(cli(&[
        "run",
        root.to_str().unwrap(),
        "--",
        "--tenant",
        "2",
        write,
        second,
    ]));
    let contains = |tenant: &str, title: &str| {
        data(command(&["--tenant", tenant, list, "{}"]))["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["title"] == title)
    };
    assert!(contains("1", "cmd-one"));
    assert!(!contains("1", "cmd-two"));
    assert!(contains("2", "cmd-two"));
    assert!(!contains("2", "cmd-one"));

    success(command(&[
        "dever.tenant.component",
        r#"{"tenant":1,"component":"demo","enabled":false}"#,
    ]));
    let output = command(&[
        "--tenant",
        "1",
        write,
        r#"{"title":"cmd-disabled","accept":true}"#,
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("component 'demo' is disabled"));
    success(command(&[
        "dever.tenant.component",
        r#"{"tenant":1,"component":"demo","enabled":true}"#,
    ]));
    assert!(!contains("1", "cmd-disabled"));

    success(command(&[
        "--tenant",
        "2",
        "demo.service.queueReport",
        r#"{"title":"cmd-job"}"#,
    ]));
    let server = Server::mode(binary, settings, port, "all");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !contains("2", "cmd-job") {
        assert!(
            Instant::now() < deadline,
            "tenant System Job did not complete"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!contains("1", "cmd-job"));
    server.stop();
}

fn data(output: Output) -> serde_json::Value {
    let decoded: serde_json::Value = serde_json::from_str(&success(output)).unwrap();
    decoded["data"].clone()
}
