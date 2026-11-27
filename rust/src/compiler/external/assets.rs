//! 业务资源逐文件显式选择，保持相对布局，不递归打包入口目录中的配置与秘密。
use super::*;

pub(super) fn prepare(directory: &Path, source: &Path, contract: &serde_json::Value) -> Result<()> {
    let root = source.parent().unwrap();
    let reserved: &[&str] = match contract["ecosystem"].as_str().unwrap() {
        "go" => &[
            "business.go",
            "dever_main.go",
            "dever_sdk",
            "worker",
            "go.mod",
            "go.sum",
        ],
        "npm" => &[
            "business.mjs",
            "dever_main.mjs",
            "dever_sdk",
            "node_modules",
            "package.json",
            "package-lock.json",
        ],
        "pip" => &[
            "business.py",
            "dever_main.py",
            "dever_sdk",
            "python",
            "pyproject.toml",
            "uv.lock",
            "requirements.txt",
        ],
        _ => unreachable!("native ecosystem"),
    };
    for name in contract["files"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        let first = Path::new(name).components().next().unwrap().as_os_str();
        if reserved.iter().any(|reserved| first == *reserved) {
            return Err(
                format!("external file conflicts with managed runtime path: {name}").into(),
            );
        }
        let path = root.join(name).canonicalize()?;
        if path == source || !path.starts_with(root) || !path.is_file() {
            return Err(format!(
                "external file must be a distinct regular file inside the entry directory: {name}"
            )
            .into());
        }
        files::write(&directory.join(name), &fs::read(path)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn declared_files_keep_layout_and_reject_escape_or_managed_paths() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir_all(source.join("parts")).unwrap();
        fs::write(source.join("entry.mjs"), "entry").unwrap();
        fs::write(source.join("parts/value.json"), "{\"value\":42}").unwrap();
        fs::write(source.join(".env"), "not selected").unwrap();
        fs::write(root.path().join("outside"), "outside").unwrap();
        std::os::unix::fs::symlink(root.path().join("outside"), source.join("escape")).unwrap();
        let entry = source.join("entry.mjs");
        let output = root.path().join("output");
        prepare(
            &output,
            &entry,
            &serde_json::json!({"ecosystem":"npm","files":["parts/value.json"]}),
        )
        .unwrap();
        assert_eq!(
            fs::read(output.join("parts/value.json")).unwrap(),
            b"{\"value\":42}"
        );
        assert!(!output.join(".env").exists());
        for file in [
            "escape",
            "entry.mjs",
            "parts",
            "package.json",
            "dever_sdk/helper.mjs",
        ] {
            assert!(
                prepare(
                    &output,
                    &entry,
                    &serde_json::json!({"ecosystem":"npm","files":[file]})
                )
                .is_err(),
                "{file}"
            );
        }
    }
}
