use super::*;

#[test]
fn blocking_password_command_preserves_mismatch_error_and_secret_boundaries() {
    let (project, _) = checked(
        "flow verify(password: Secret, hash: Text) (valid: Bool)\n| step | kind | do |\n| valid | calc | blocking(dever.crypto.passwordVerify(password, hash)) |\ncmd verify = verify\n",
        "blocking-command",
    );
    let path = project.sources[0].path.to_str().unwrap();
    let binary = project.sources[0].path.parent().unwrap().join("verify");
    success(cli(&["fmt", path]));
    success(cli(&[
        "build",
        path,
        "--profile",
        "dev",
        "--output",
        binary.to_str().unwrap(),
    ]));
    let password = "public-test-only-password";
    let secret = dever_runtime::value::secret::Secret::from_input(password.as_bytes().to_vec());
    let hash = dever_runtime::crypto::password_hash(&secret).unwrap();
    for (input, valid) in [(password, true), ("different-test-password", false)] {
        let output = Command::new(&binary)
            .args([
                "main.main.verify",
                &serde_json::json!({"password": input, "hash": hash}).to_string(),
            ])
            .output()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&success(output)).unwrap();
        assert_eq!(value["data"], valid);
    }
    let output = Command::new(&binary)
        .args([
            "main.main.verify",
            &serde_json::json!({"password": password, "hash": "invalid"}).to_string(),
        ])
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("VerifyResult.Failed"));
    assert!(!error.contains(password));
}

#[test]
fn blocking_requires_a_known_synchronous_target_and_cannot_hide_in_async_code() {
    let prefix = r#"
identity(value: Int) (out: Int) { out = value }
flow verify(password: Secret, hash: Text) (out: Bool)
| step | kind | do |
| out | flow | dever.crypto.passwordVerify(password, hash) |
flow offload(password: Secret, hash: Text) (out: Bool)
| step | kind | do |
| out | calc | blocking(verify(password, hash)) |
"#;
    let cases = [
        "flow apply(action: handler(value: Int) (out: Int)) (out: Int)\n| step | kind | do |\n| out | calc | blocking(action(1)) |\nflow bad() (out: Int)\n| step | kind | do |\n| out | flow | apply(identity) |",
        "flow bad() (out: Int)\n| step | kind | do |\n| out | calc | blocking(identity(1)) |",
        "flow bad() ()\n| step | kind | do |\n| - | calc | blocking(dever.time.sleep(0)) |",
        "flow bad() (out: DateTime)\n| step | kind | do |\n| out | calc | blocking(dever.time.now()) |",
        "flow bad(password: Secret, hash: Text) (out: Bool)\n| step | kind | do |\n| out | calc | parallel(verify(password, hash)) |",
        "flow bad(password: Secret, hash: Text) (out: Bool)\n| step | kind | do |\n| out | calc | blocking(offload(password, hash)) |",
        "bad(password: Secret, hash: Text) (out: Bool) { out = blocking(verify(password, hash)) }",
        "flow bad(password: Secret, hash: Text) (out: Bool)\n| step | kind | do |\n| - | flow | dever.time.sleep(0) |\n| out | flow | verify(password, hash) |",
        "flow bad(password: Secret, hash: Text) (out: Bool)\n| step | kind | parallel | do |\n| - | flow | work | dever.time.sleep(0) |\n| out | flow | work | verify(password, hash) |",
        "flow bad(password: Secret, hash: Text) (out: Bool)\n| step | kind | do |\n| out | calc | wait(blocking(verify(password, hash))) |",
    ];
    for (index, source) in cases.iter().enumerate() {
        let path = directory(&format!("blocking-invalid-{index}")).join("app.dever");
        fs::write(&path, format!("{prefix}{source}\n")).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        let error = program::check(&project.declarations, &project.modules)
            .err()
            .expect(source);
        assert!(matches!(error.code, "C013" | "C014"), "{index}: {error:?}");
    }
}

#[test]
fn blocking_propagates_effects_formats_and_navigates_real_password_operations() {
    let (project, program) = checked(include_str!("../../native/blocking.dever"), "blocking-docs");
    let target = program
        .functions
        .iter()
        .find(|f| f.signature.name == "dever.crypto.app.passwordVerify")
        .unwrap();
    assert!(target.effects.blocking && !target.effects.suspends);
    let entry = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.verify")
        .unwrap();
    assert!(entry.effects.tasks && entry.effects.suspends && !entry.effects.blocking);
    let path = project.sources[0].path.to_str().unwrap();
    success(cli(&["fmt", path]));
    success(cli(&["fmt", path, "--check"]));
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.verify"), 1, true).unwrap();
    let text = serde_json::to_string(&index).unwrap();
    assert!(
        text.contains("线程池执行同步阻塞调用") && text.contains("dever.crypto.app.passwordVerify")
    );
}
