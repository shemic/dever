//! Go 自己完成模块解算、校验和编译；入口只绑定 Port 操作，不复制 SDK 协议。
use super::*;

pub(super) fn resolve(
    source: &Path,
    contract: &serde_json::Value,
    previous: Option<&NativeLock>,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let tool = tools::go(true)?;
    let parent = source.parent().unwrap();
    for name in ["go.mod", "go.sum"] {
        let path = parent.join(name);
        if path.is_file() {
            let digest = sha(&fs::read(&path)?);
            if !previous.is_some_and(|lock| {
                lock.files
                    .iter()
                    .any(|(locked, hash)| path.ends_with(locked) && *hash == digest)
            }) {
                return Err(format!("{} is not the unchanged compiler-owned native lock; use a separate external source directory", path.display()).into());
            }
        }
    }
    let temporary = tempfile::tempdir()?;
    let directory = temporary.path();
    prepare(directory, source, contract)?;
    let requested: Vec<String> = serde_json::from_value(contract["libraries"].clone())?;
    let locked = previous.is_some_and(|lock| lock.requested == requested);
    if locked {
        for name in ["go.mod", "go.sum"] {
            fs::copy(parent.join(name), directory.join(name))?;
        }
    } else {
        run(tools::command(&tool, directory, true)?.args([
            "mod",
            "init",
            "dever.external/worker",
        ]))?;
        run(tools::command(&tool, directory, true)?.args(["mod", "edit", "-go=1.25.0"]))?;
        for library in &requested {
            run(tools::command(&tool, directory, true)?.args([
                "mod",
                "edit",
                &format!("-require={library}"),
            ]))?;
        }
    }
    sdk(&tool, directory, true)?;
    if locked {
        run(tools::command(&tool, directory, true)?.args(["mod", "download", "all"]))?;
    } else {
        run(tools::command(&tool, directory, true)?.args(["mod", "tidy"]))?;
    }
    let output = tools::command(&tool, directory, true)?
        .args(["mod", "edit", "-json"])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    let module: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    for dependency in module["Require"].as_array().unwrap() {
        if dependency["Indirect"] == false && dependency["Path"] != "dever/component" {
            let name = format!(
                "{}@{}",
                dependency["Path"].as_str().unwrap(),
                dependency["Version"].as_str().unwrap()
            );
            if !requested.contains(&name) {
                return Err(format!(
                    "Go resolved an undeclared direct dependency: {name}; declare it with lib"
                )
                .into());
            }
        }
    }
    compile(
        &tool,
        directory,
        true,
        crate::compiler::build::Target::host()?,
    )?;
    // SDK 属于编译器；项目的原生锁只保存业务依赖，不写绝对 SDK 路径。
    run(tools::command(&tool, directory, true)?.args([
        "mod",
        "edit",
        "-droprequire=dever/component",
        "-dropreplace=dever/component",
    ]))?;
    let mut files = Vec::new();
    for name in ["go.mod", "go.sum"] {
        let bytes = match fs::read(directory.join(name)) {
            Ok(bytes) => bytes,
            Err(error) if name == "go.sum" && error.kind() == std::io::ErrorKind::NotFound => {
                Vec::new()
            }
            Err(error) => return Err(error.into()),
        };
        files.push((parent.join(name), bytes));
    }
    Ok(files)
}

pub(super) fn build(
    directory: &Path,
    source: &Path,
    contract: &serde_json::Value,
    target: crate::compiler::build::Target,
) -> Result<PathBuf> {
    let tool = tools::go(false)?;
    fs::create_dir_all(directory)?;
    // 每次只编译本次显式选择的文件，删除 file 声明不能留下仍参与编译的旧源码。
    let temporary = tempfile::tempdir_in(directory)?;
    let tree = temporary.path();
    prepare(tree, source, contract)?;
    for name in ["go.mod", "go.sum"] {
        files::write(
            &tree.join(name),
            &fs::read(source.parent().unwrap().join(name))?,
        )?;
    }
    sdk(&tool, tree, false)?;
    let binary = compile(&tool, tree, false, target)?;
    let output = directory.join("worker");
    fs::rename(binary, &output)?;
    Ok(output)
}

fn sdk(tool: &Path, directory: &Path, online: bool) -> Result<()> {
    run(tools::command(tool, directory, online)?.args([
        "mod",
        "edit",
        "-require=dever/component@v0.0.0",
        "-replace=dever/component=./dever_sdk",
    ]))
}

fn compile(
    tool: &Path,
    directory: &Path,
    online: bool,
    target: crate::compiler::build::Target,
) -> Result<PathBuf> {
    run(tools::command(tool, directory, online)?
        .env(
            "GOARCH",
            match target {
                crate::compiler::build::Target::LinuxX86_64 => "amd64",
                crate::compiler::build::Target::LinuxAarch64 => "arm64",
            },
        )
        .args([
            "build",
            "-mod=readonly",
            "-buildvcs=false",
            "-trimpath",
            "-o",
            "worker",
            ".",
        ]))?;
    Ok(directory.join("worker"))
}

fn prepare(directory: &Path, source: &Path, contract: &serde_json::Value) -> Result<()> {
    assets::prepare(directory, source, contract)?;
    files::write(&directory.join("business.go"), &fs::read(source)?)?;
    let sdk = crate::compiler::root()?.join("sdk/go");
    for name in ["go.mod", "component.go", "types.go", "wire.go"] {
        files::write(
            &directory.join("dever_sdk").join(name),
            &fs::read(sdk.join(name))?,
        )?;
    }
    let mut entry = format!(
        "package main\nimport (\"fmt\";\"os\"; component \"dever/component\")\nfunc main() {{ w,err:=component.New([]byte({}),map[string]component.Handler{{",
        serde_json::to_string(&contract.to_string())?
    );
    for operation in contract["operations"].as_array().unwrap() {
        let name = operation.as_str().unwrap();
        // 操作名已按语言标识符检查；Go 只将首字母改为导出形式。
        entry.push_str(&format!(
            "{name:?}:{}{},",
            name[..1].to_ascii_uppercase(),
            &name[1..]
        ));
    }
    entry.push_str("}); if err==nil {err=w.Serve(os.Stdin,os.Stdout)}; if err!=nil {fmt.Fprintln(os.Stderr,err);os.Exit(1)} }\n");
    files::write(&directory.join("dever_main.go"), entry.as_bytes())?;
    Ok(())
}
