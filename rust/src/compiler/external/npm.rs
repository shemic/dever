//! npm 管理原生锁和完整依赖目录；SDK 与业务文件保持普通 ESM 模块。
use super::*;

pub(super) fn resolve(
    source: &Path,
    contract: &serde_json::Value,
    previous: Option<&NativeLock>,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let node = tools::node(true)?;
    let parent = source.parent().unwrap();
    let temporary = tempfile::tempdir()?;
    let directory = temporary.path();
    let manifest = manifest(contract)?;
    let mut locked = false;
    for name in ["package.json", "package-lock.json"] {
        let path = parent.join(name);
        if path.exists() {
            let bytes = fs::read(&path)?;
            if !previous.is_some_and(|lock| {
                lock.files
                    .iter()
                    .any(|(key, digest)| path.ends_with(key) && *digest == sha(&bytes))
            }) {
                return Err(format!(
                    "{} is not the unchanged compiler-owned native lock",
                    path.display()
                )
                .into());
            }
            if name == "package.json" {
                locked = bytes == manifest;
            }
            fs::write(directory.join(name), bytes)?;
        }
    }
    fs::write(directory.join("package.json"), &manifest)?;
    if !locked {
        run(command(&node, directory)?.args([
            "install",
            "--package-lock-only",
            "--no-audit",
            "--no-fund",
        ]))?;
    }
    run(command(&node, directory)?.args(["ci", "--no-audit", "--no-fund"]))?;
    prepare(directory, source, contract)?;
    run(Command::new(&node)
        .arg("--check")
        .arg(directory.join("business.mjs")))?;
    ["package.json", "package-lock.json"]
        .into_iter()
        .map(|name| Ok((parent.join(name), fs::read(directory.join(name))?)))
        .collect()
}

pub(super) fn build(
    directory: &Path,
    source: &Path,
    contract: &serde_json::Value,
) -> Result<Artifact> {
    let node = tools::node(false)?;
    // npm ci 的完整安装目录归本次构建，失败不发布半份运行资源。
    fs::create_dir_all(directory)?;
    let temporary = tempfile::tempdir_in(directory)?;
    let tree = temporary.path();
    for name in ["package.json", "package-lock.json"] {
        fs::copy(source.parent().unwrap().join(name), tree.join(name))?;
    }
    if fs::read(tree.join("package.json"))? != manifest(contract)? {
        return Err(
            "npm manifest differs from compiler SDK dependencies; run dever lib install".into(),
        );
    }
    run(command(&node, tree)?.args(["ci", "--offline", "--no-audit", "--no-fund"]))?;
    prepare(tree, source, contract)?;
    run(Command::new(&node)
        .arg("--check")
        .arg(tree.join("business.mjs")))?;
    fs::remove_file(tree.join("package-lock.json"))?;
    let resource = directory.join("resources.tar.gz");
    let (bytes, libraries) = super::resources::archive(tree, directory, &[])?;
    files::write(&resource, &bytes)?;
    Ok(Artifact {
        executable: node,
        resources: Some(resource),
        arguments: vec!["resources/dever_main.mjs".into()],
        libraries,
        python_home: None,
    })
}

fn manifest(contract: &serde_json::Value) -> Result<Vec<u8>> {
    let sdk: serde_json::Value = serde_json::from_slice(&fs::read(
        crate::compiler::root()?.join("sdk/javascript/package.json"),
    )?)?;
    let mut dependencies: BTreeMap<String, String> =
        serde_json::from_value(sdk["dependencies"].clone())?;
    for library in contract["libraries"].as_array().unwrap() {
        let (name, version) = library.as_str().unwrap().rsplit_once('@').unwrap();
        if let Some(sdk) = dependencies.insert(name.into(), version.into())
            && sdk != version
        {
            return Err(format!("npm library conflicts with the SDK dependency: {name}").into());
        }
    }
    Ok(serde_json::to_vec_pretty(
        &serde_json::json!({"name":"dever-external-worker","version":"0.0.1","private":true,"type":"module","dependencies":dependencies}),
    )?)
}

fn command(node: &Path, directory: &Path) -> Result<Command> {
    let mut command = Command::new(node);
    command
        .arg(
            node.parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("lib/node_modules/npm/bin/npm-cli.js"),
        )
        .current_dir(directory)
        .env("npm_config_cache", tools::cache()?.join("npm"));
    let mut paths = vec![node.parent().unwrap().to_owned()];
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path));
    }
    command.env("PATH", std::env::join_paths(paths)?);
    Ok(command)
}

fn prepare(directory: &Path, source: &Path, contract: &serde_json::Value) -> Result<()> {
    assets::prepare(directory, source, contract)?;
    files::write(&directory.join("business.mjs"), &fs::read(source)?)?;
    let sdk = crate::compiler::root()?.join("sdk/javascript");
    for name in ["dever_component.mjs", "wire.mjs", "types.mjs"] {
        files::write(
            &directory.join("dever_sdk").join(name),
            &fs::read(sdk.join(name))?,
        )?;
    }
    let mut entry = format!(
        "import {{Worker,main}} from './dever_sdk/dever_component.mjs';\nimport * as business from './business.mjs';\nconst worker=new Worker({},{{",
        contract
    );
    for operation in contract["operations"].as_array().unwrap() {
        let name = operation.as_str().unwrap();
        entry.push_str(&format!("{name:?}:business.{name},"));
    }
    entry.push_str("});\nawait main(worker);\n");
    files::write(&directory.join("dever_main.mjs"), entry.as_bytes())?;
    Ok(())
}
