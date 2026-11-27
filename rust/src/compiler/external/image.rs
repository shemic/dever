//! patchelf 负责 ELF 重写；运行时仅填入它预留的解释器路径，不另写 ELF 编辑器。
use super::*;

pub(super) fn install(program: &Program, sources: &[Source]) -> Result<()> {
    for function in &program.functions {
        let Body::Statements { statements, .. } = &function.body else {
            continue;
        };
        for statement in statements {
            let value = statement.value();
            let ExpressionKind::Builtin(builtin, _) = &value.kind else {
                continue;
            };
            let entry = match builtin {
                Builtin::Command { entry, .. } => entry,
                Builtin::Worker {
                    entry, contract, ..
                } => {
                    let contract: serde_json::Value = serde_json::from_str(contract)?;
                    match contract["ecosystem"].as_str().unwrap() {
                        "go" => continue,
                        "npm" | "pip" => {
                            tools::patchelf(true)?;
                            return Ok(());
                        }
                        _ => entry,
                    }
                }
                _ => continue,
            };
            let bytes = fs::read(project::external::path(&sources[value.span.source], entry))?;
            if goblin::elf::Elf::parse(&bytes)?.interpreter.is_some() {
                tools::patchelf(true)?;
                return Ok(());
            }
        }
    }
    Ok(())
}

pub(crate) fn relocate(source: &Path, directory: &Path) -> Result<(PathBuf, u64, usize)> {
    let tool = tools::patchelf(false)?;
    fs::create_dir_all(directory)?;
    let target = directory.join("program");
    fs::copy(source, &target)?;
    // Linux 的 PT_INTERP 上限为 PATH_MAX（含 NUL）。填充空间与具体临时目录无关。
    let interpreter = format!("/{}", "x".repeat(4094));
    run(Command::new(tool)
        .args([
            // Node 和 BOLT Python 的 LOAD 段有原始覆盖顺序，不能重排程序头。
            "--no-sort",
            "--set-interpreter",
            &interpreter,
            "--force-rpath",
            "--set-rpath",
            "$ORIGIN/lib",
        ])
        .arg(&target))?;
    let bytes = fs::read(&target)?;
    let elf = goblin::elf::Elf::parse(&bytes)?;
    let header = elf
        .program_headers
        .iter()
        .find(|header| header.p_type == goblin::elf::program_header::PT_INTERP)
        .ok_or("patchelf output lacks an ELF interpreter")?;
    Ok((target, header.p_offset, header.p_filesz as usize))
}
