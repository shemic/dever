//! uv 原生锁与带 hash 的安装直接复用；Python 标准库、扩展和 SDK 随产物交付。
use super::*;

pub(super) fn resolve(
    source: &Path,
    contract: &serde_json::Value,
    previous: Option<&NativeLock>,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let uv = tools::uv(true)?;
    let temporary = tempfile::tempdir()?;
    let directory = temporary.path();
    let python = tools::python(&uv, directory, true)?;
    let parent = source.parent().unwrap();
    let manifest = manifest(contract)?;
    let mut locked = false;
    for name in ["pyproject.toml", "uv.lock"] {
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
            if name == "pyproject.toml" {
                locked = bytes == manifest;
            }
            fs::write(directory.join(name), bytes)?;
        }
    }
    fs::write(directory.join("pyproject.toml"), manifest)?;
    prepare(directory, source, contract)?;
    let mut lock = tools::uv_command(&uv, directory, true)?;
    lock.args(["lock", "--python"]).arg(&python);
    if locked {
        lock.arg("--locked");
    }
    run(&mut lock)?;
    install(&uv, &python, directory, &directory.join("packages"), true)?;
    ["pyproject.toml", "uv.lock"]
        .into_iter()
        .map(|name| Ok((parent.join(name), fs::read(directory.join(name))?)))
        .collect()
}

pub(super) fn build(
    directory: &Path,
    source: &Path,
    contract: &serde_json::Value,
) -> Result<Artifact> {
    let uv = tools::uv(false)?;
    fs::create_dir_all(directory)?;
    let temporary = tempfile::tempdir_in(directory)?;
    let tree = temporary.path();
    let python = tools::python(&uv, tree, false)?;
    for name in ["pyproject.toml", "uv.lock"] {
        fs::copy(source.parent().unwrap().join(name), tree.join(name))?;
    }
    if fs::read(tree.join("pyproject.toml"))? != manifest(contract)? {
        return Err(
            "Python manifest differs from compiler SDK dependencies; run dever lib install".into(),
        );
    }
    prepare(tree, source, contract)?;
    let home = tree.join("python");
    copy_library(
        &python.parent().unwrap().parent().unwrap().join("lib"),
        &home.join("lib"),
    )?;
    install(
        &uv,
        &python,
        tree,
        &home.join("lib/python3.12/site-packages"),
        false,
    )?;
    for name in [
        "pyproject.toml",
        "uv.lock",
        "requirements.txt",
        "dever_sdk/pyproject.toml",
    ] {
        fs::remove_file(tree.join(name))?;
    }
    let (bytes, libraries) = super::resources::archive(tree, directory, &[home.join("lib")])?;
    let resource = directory.join("resources.tar.gz");
    files::write(&resource, &bytes)?;
    Ok(Artifact {
        executable: python,
        resources: Some(resource),
        arguments: vec!["resources/dever_main.py".into()],
        libraries,
        python_home: Some("resources/python".into()),
    })
}

fn manifest(contract: &serde_json::Value) -> Result<Vec<u8>> {
    let mut dependencies = vec!["dever-component".to_owned()];
    for library in contract["libraries"].as_array().unwrap() {
        let (name, version) = library.as_str().unwrap().rsplit_once('@').unwrap();
        dependencies.push(format!("{name}=={version}"));
    }
    Ok(format!("[project]\nname = \"dever-external-worker\"\nversion = \"0.0.1\"\nrequires-python = \"==3.12.*\"\ndependencies = {}\n[tool.uv.sources]\ndever-component = {{ path = \"dever_sdk\" }}\n",serde_json::to_string(&dependencies)?).into_bytes())
}

fn prepare(directory: &Path, source: &Path, contract: &serde_json::Value) -> Result<()> {
    assets::prepare(directory, source, contract)?;
    files::write(&directory.join("business.py"), &fs::read(source)?)?;
    let sdk = crate::compiler::root()?.join("sdk/python");
    for name in ["pyproject.toml", "dever_component.py"] {
        files::write(
            &directory.join("dever_sdk").join(name),
            &fs::read(sdk.join(name))?,
        )?;
    }
    let mut entry = format!(
        "import json,sys\nfrom pathlib import Path\nsys.path.insert(0,str(Path(__file__).parent/'dever_sdk'))\nfrom dever_component import Worker,main\nimport business\nmanifest=json.loads({})\nhandlers={{",
        serde_json::to_string(&contract.to_string())?
    );
    for operation in contract["operations"].as_array().unwrap() {
        let name = operation.as_str().unwrap();
        entry.push_str(&format!("{name:?}:business.{name},"));
    }
    entry.push_str("}\nmain(Worker(manifest,handlers))\n");
    files::write(&directory.join("dever_main.py"), entry.as_bytes())?;
    Ok(())
}

fn install(uv: &Path, python: &Path, directory: &Path, target: &Path, online: bool) -> Result<()> {
    run(tools::uv_command(uv, directory, online)?.args([
        "export",
        "--frozen",
        "--no-dev",
        "--no-emit-project",
        "--no-emit-package",
        "dever-component",
        "--format",
        "requirements.txt",
        "--output-file",
        "requirements.txt",
    ]))?;
    run(tools::uv_command(uv, directory, online)?
        .args([
            "pip",
            "sync",
            "requirements.txt",
            "--require-hashes",
            "--python",
        ])
        .arg(python)
        .arg("--target")
        .arg(target))
}

fn copy_library(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_library(&entry.path(), &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            return Err("Python distribution contains a special file".into());
        }
    }
    Ok(())
}
