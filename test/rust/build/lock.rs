use super::*;

#[test]
fn runtime_feature_changes_refresh_generated_lock_without_changing_core_versions() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temporary =
        std::env::temp_dir().join(format!("dever-feature-lock-{}-{stamp}", std::process::id()));
    let root = temporary.join("core");
    let runtime = root.join("src/runtime");
    let generated = temporary.join("generated");
    fs::create_dir_all(&runtime).unwrap();
    fs::create_dir_all(&generated).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "lock-core"
version = "0.0.1"
edition = "2024"
[workspace]
members = ["src/runtime"]
[dependencies]
lock-runtime = { path = "src/runtime", features = ["client", "server"] }
"#,
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(runtime.join("lib.rs"), "").unwrap();
    let manifest = r#"[package]
name = "lock-runtime"
version = "0.0.1"
edition = "2024"
[lib]
path = "lib.rs"
[dependencies]
bytes = { version = "=1.12.1", optional = true }
[features]
client = []
server = ["dep:bytes"]
"#;
    fs::write(runtime.join("Cargo.toml"), manifest).unwrap();
    fs::write(
        generated.join("Cargo.toml"),
        format!(
            r#"[package]
name = "lock-client"
version = "0.0.1"
edition = "2024"
[lib]
path = "lib.rs"
[dependencies]
lock-runtime = {{ path = {:?}, features = ["client"] }}
"#,
            runtime
        ),
    )
    .unwrap();
    fs::write(generated.join("lib.rs"), "").unwrap();
    metadata(&root, false).unwrap();
    let core_lock = fs::read(root.join("Cargo.lock")).unwrap();
    prepare_lock(&root, &generated, true).unwrap();
    assert!(
        !packages(&metadata(&generated, true).unwrap())
            .iter()
            .any(|(name, _, _)| name == "bytes")
    );
    fs::write(
        runtime.join("Cargo.toml"),
        manifest.replace("client = []", "client = [\"dep:bytes\"]"),
    )
    .unwrap();
    metadata(&root, true).unwrap();
    assert_eq!(fs::read(root.join("Cargo.lock")).unwrap(), core_lock);
    assert!(metadata(&generated, true).is_err());
    prepare_lock(&root, &generated, false).unwrap();
    assert!(
        packages(&metadata(&generated, true).unwrap())
            .iter()
            .any(|(name, _, _)| name == "bytes")
    );
    prepare_lock(&root, &generated, false).unwrap();
    metadata(&generated, true).unwrap();
    fs::remove_dir_all(temporary).unwrap();
}
