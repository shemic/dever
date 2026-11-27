//! 已检查的程序由同一类型系统构造，后续生成和索引不重做语义判断。

pub mod check;
mod files;
pub mod format;
pub mod model;

pub mod build;
pub mod client;
pub mod emit;
pub mod external;
pub mod inspect;
pub mod package;
pub mod project;

pub mod testing;

/// 发行启动器提供随包资源根；源码构建使用编译时目录，指定的根失效时直接报错。
pub(crate) fn root() -> std::io::Result<std::path::PathBuf> {
    let root = match std::env::var_os("DEVER_ROOT") {
        Some(path) => {
            let path = std::path::PathBuf::from(path);
            if !path.is_absolute() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "DEVER_ROOT must be an absolute directory",
                ));
            }
            path
        }
        None => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
    };
    root.canonicalize()
}

/// 只读主目录的构建环境可显式选择 Dever 自有缓存，不改 HOME 或系统工具。
pub(crate) fn home() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    if let Some(path) = std::env::var_os("DEVER_HOME") {
        let path = std::path::PathBuf::from(path);
        if !path.is_absolute() {
            return Err("DEVER_HOME must be an absolute directory".into());
        }
        return Ok(path);
    }
    Ok(
        std::path::PathBuf::from(std::env::var_os("HOME").ok_or("HOME or DEVER_HOME is required")?)
            .join(".dever"),
    )
}
