use super::*;

#[test]
fn calendar_executes_errors_arithmetic_and_ordered_loops() {
    for profile in [Profile::Dev, Profile::Release] {
        let binary = build(
            "calendar",
            include_str!("calendar.dever"),
            Some(include_str!("calendar.rs.txt")),
            profile,
        );
        let output = Command::new(binary).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn calendar_protocol_normalizes_once_and_reports_invalid_dates_and_outputs() {
    let binary = build(
        "calendar-command",
        include_str!("calendar.dever"),
        None,
        Profile::Dev,
    );
    let run = |name: &str, input: &str| Command::new(&binary).args([name, input]).output().unwrap();
    for name in ["main.main.echo", "main.main.json"] {
        let input = r#"{"value":{"start":"2024-02-29T12:34:56.12+08:00","day":"2024-02-29","at":"12:00:00.000","delay":-1}}"#;
        let output = run(name, input);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: dever_runtime::wire::serde_json::Value =
            dever_runtime::wire::serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            result["data"],
            dever_runtime::wire::serde_json::json!({"start":"2024-02-29T04:34:56.120Z","day":"2024-02-29","at":"12:00:00","delay":-1})
        );
        for invalid in [
            input.replace("2024-02-29", "2023-02-29"),
            input.replace("12:00:00.000", "24:00:00"),
            input.replace(":-1", ":1.0"),
            input.replace(":-1", ":\"1\""),
        ] {
            let output = run(name, &invalid);
            assert!(!output.status.success(), "{invalid}");
            assert!(output.stdout.is_empty());
        }
    }
    let output = run("main.main.invalid", r#"{"millis":9223372036854775807}"#);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("calendar range"));
}
