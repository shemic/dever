//! web 是明确的公开成品目录，按原路径内嵌；不构建前端、不读取工作区其他目录。
use crate::compiler::emit::Generated;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct Asset {
    pub component: String,
    pub name: String,
    pub path: PathBuf,
}

pub(super) fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|v| v.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(super) fn collect(component: &str, root: &Path) -> io::Result<Vec<Asset>> {
    super::front::require_directory(root)?;
    let mut output = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or_else(|| io::Error::other("web filenames must be UTF-8"))?
                .to_owned();
            if name.split('/').any(|part| part.starts_with('.')) {
                return Err(io::Error::other(
                    "web directory cannot contain hidden files",
                ));
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                output.push(Asset {
                    component: component.into(),
                    name,
                    path,
                });
            } else {
                return Err(io::Error::other(
                    "web resources must be regular files, not symlinks or devices",
                ));
            }
        }
    }
    if output.is_empty() {
        return Err(io::Error::other(format!(
            "{}: front has no files",
            root.display()
        )));
    }
    Ok(output)
}

pub(crate) fn emit(assets: &[Asset]) -> Generated {
    use std::fmt::Write;
    let mut text =
        String::from("fn web_assets()-> &'static [dever_runtime::api::web::Asset] { &[\n");
    for asset in assets {
        writeln!(text, "dever_runtime::api::web::Asset{{component:{:?},name:{:?},content_type:{:?},bytes:include_bytes!({:?})}},", asset.component, asset.name, content_type(&asset.path), asset.path).unwrap();
    }
    text.push_str("] }\n");
    Generated {
        text,
        mappings: Vec::new(),
    }
}
