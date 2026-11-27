//! Cargo 维护依赖图和锁；首次生成只允许使用核心锁中已有的依赖版本。

use super::*;
use serde_json::Value;
use std::collections::BTreeSet;
#[cfg(test)]
#[path = "../../../../test/rust/build/lock.rs"]
mod tests;

fn command() -> Result<Command> {
    if std::env::var_os("DEVER_ROOT").is_some() {
        Ok(Command::new(
            crate::compiler::root()?.join("toolchain/bin/cargo"),
        ))
    } else {
        let mut command = Command::new("cargo");
        command.arg("+1.95.0");
        Ok(command)
    }
}

fn metadata(directory: &Path, locked: bool) -> Result<Value> {
    let mut command = command()?;
    command.args(["metadata", "--offline", "--format-version=1"]);
    if locked {
        command.args(["--locked", "--all-features"]);
    }
    let output = command.current_dir(directory).output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn packages(metadata: &Value) -> BTreeSet<(String, String, String)> {
    metadata["packages"]
        .as_array()
        .expect("Cargo metadata packages")
        .iter()
        .filter_map(|package| {
            package["source"].as_str().map(|source| {
                (
                    package["name"].as_str().unwrap().into(),
                    package["version"].as_str().unwrap().into(),
                    source.into(),
                )
            })
        })
        .collect()
}

pub(super) fn prepare_lock(root: &Path, directory: &Path, changed: bool) -> Result<()> {
    let lock = fs::read(root.join("Cargo.lock"))?;
    // 依赖版本不变时，运行库 feature 仍可能改变生成项目的锁闭包。
    let mut identity = Sha256::new();
    identity.update(Sha256::digest(&lock));
    for path in ["Cargo.toml", "src/runtime/Cargo.toml"] {
        identity.update(Sha256::digest(fs::read(root.join(path))?));
    }
    let identity = format!("{:x}", identity.finalize());
    let marker = directory.join("core-lock.sha256");
    let previous = match fs::read_to_string(&marker) {
        Ok(value) => Some(value),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if !changed && previous.as_deref() == Some(&identity) && directory.join("Cargo.lock").is_file()
    {
        return Ok(());
    }
    let expected = packages(&metadata(root, true)?);
    crate::compiler::files::write(&directory.join("Cargo.lock"), &lock)?;
    let actual = packages(&metadata(directory, false)?);
    if !actual.is_subset(&expected) {
        return Err(format!(
            "generated dependencies differ from core lock: {:?}",
            actual.difference(&expected).collect::<Vec<_>>()
        )
        .into());
    }
    crate::compiler::files::write(&marker, identity.as_bytes())?;
    Ok(())
}

pub(super) fn build(
    directory: &Path,
    target: &Path,
    profile: Profile,
    generated: &BTreeMap<String, emit::Generated>,
    sources: &[crate::syntax::source::Source],
    platform: Target,
) -> Result<()> {
    let mut command = command()?;
    command
        .args([
            "build",
            "--locked",
            "--offline",
            "--message-format=json",
            "--target-dir",
        ])
        .arg(target)
        // rustc 1.95 在万层直接调用链上默认线程栈溢出；独立 Rust 同样复现。
        // 使用其诊断建议的固定栈大小，整体地址空间与 RSS 验收预算不变。
        .env("RUST_MIN_STACK", "16777216")
        .current_dir(directory);
    if matches!(profile, Profile::Release) {
        command.arg("--release");
    }
    if platform != Target::host()? {
        command.args(["--target", platform.triple()]);
    }
    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }
    let mut diagnostics = String::from_utf8_lossy(&output.stderr).into_owned();
    for line in output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let event: Value = serde_json::from_slice(line)?;
        if event["reason"] != "compiler-message" {
            continue;
        }
        files::diagnostic(&event["message"], generated, sources, &mut diagnostics);
    }
    crate::compiler::files::write(&directory.join("build.log"), diagnostics.as_bytes())?;
    Err(format!("native build failed ({}):\n{diagnostics}", output.status).into())
}
