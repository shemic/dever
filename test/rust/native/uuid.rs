use super::*;

#[test]
fn opaque_id_moves_text_without_allocating_or_changing_its_contents() {
    let source = r#"
roundTrip(text: Text) (out: Text) {
  out = dever.id.toText(dever.id.fromText(text))
}
fromText(text: Text) (out: Id) { out = dever.id.fromText(text) }
equal(left: Id, right: Id) (out: Bool) { out = left == right }
lookup(value: Id) (out: Int?) {
  values: Map<Id, Int> = {}
  out = get(put(values, value, 7), value)
}
type Opaque { value: Id }
jsonRoundTrip(value: Opaque) (out: Opaque) {
  out = dever.json.decode(dever.json.encode(value))
}
"#;
    let assertions = r#"
        let text = String::from("  中文-id:Not-A-UUID  ");
        let pointer = text.as_ptr();
        let result = @roundTrip@(text);
        assert_eq!(result, "  中文-id:Not-A-UUID  ");
        assert_eq!(result.as_ptr(), pointer);
        assert!(@equal@(&@fromText@("id".into()), &@fromText@("id".into())));
        assert!(!@equal@(&@fromText@("id".into()), &@fromText@("ID".into())));
        assert_eq!(@lookup@(@fromText@("lookup".into())), Some(7));
        let input = @Opaque@ { f0: @fromText@("  unchanged  ".into()) };
        assert_eq!(@jsonRoundTrip@(&input).unwrap(), input);
    "#;
    let binary = build("opaque-id", source, Some(assertions), Profile::Dev);
    let output = Command::new(binary).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn uuid_executes_as_an_inline_value_and_checks_only_its_text_boundary() {
    for profile in [Profile::Dev, Profile::Release] {
        let binary = build(
            "uuid",
            include_str!("uuid.dever"),
            Some(include_str!("uuid.rs.txt")),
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
fn uuid_command_and_json_codecs_keep_strict_inputs_and_canonical_outputs() {
    let binary = build(
        "uuid-command",
        include_str!("uuid.dever"),
        None,
        Profile::Dev,
    );
    let run = |name: &str, value: &str| Command::new(&binary).args([name, value]).output().unwrap();
    for name in ["main.main.echo", "main.main.json"] {
        let input = r#"{"value":{"value":"550E8400-E29B-41D4-A716-446655440000","previous":null}}"#;
        let output = run(name, input);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: dever_runtime::wire::serde_json::Value =
            dever_runtime::wire::serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            result["data"]["value"],
            "550e8400-e29b-41d4-a716-446655440000"
        );
        assert!(result["data"]["previous"].is_null());
        for invalid in [
            input.replace(
                "550E8400-E29B-41D4-A716-446655440000",
                "550E8400E29B41D4A716446655440000",
            ),
            input.replace(r#""550E8400-E29B-41D4-A716-446655440000""#, "1"),
            input.replace(r#""550E8400-E29B-41D4-A716-446655440000""#, "null"),
        ] {
            let output = run(name, &invalid);
            assert!(!output.status.success(), "{invalid}");
            assert!(output.stdout.is_empty());
        }
    }
}
