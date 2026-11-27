//! 说明通过二级标题绑定已检查符号；文档不改变代码的类型、权限或调用关系。

use super::{File, Index};
use crate::compiler::project::Project;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io};

#[derive(Serialize)]
pub struct Description {
    pub symbol: String,
    pub file: usize,
    pub line: usize,
    pub markdown: String,
}

pub(super) fn read(project: &Project, index: &mut Index) -> io::Result<()> {
    let domains = project
        .modules
        .iter()
        .zip(&project.sources)
        .filter(|(module, _)| !module.standalone && !module.bundled_library())
        .map(|(module, source)| {
            let relative = std::path::Path::new("module")
                .join(&module.component)
                .join(&module.domain);
            source
                .path
                .ancestors()
                .find(|path| path.ends_with(&relative))
                .unwrap()
                .to_path_buf()
        })
        .collect::<BTreeSet<_>>();
    let mut documents = BTreeSet::new();
    for domain in domains {
        let entries = match fs::read_dir(domain.join("doc")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "md")
            {
                documents.insert(entry.path());
            }
        }
    }
    let names = index
        .symbols
        .iter()
        .map(|symbol| symbol.source_name.as_str())
        .collect::<BTreeSet<_>>();
    let mut described = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for path in documents {
        let text = fs::read_to_string(&path)?;
        let file = index.documentation_files.len();
        index.documentation_files.push(File {
            path: path.to_string_lossy().into_owned(),
            sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        });
        for (symbol, line, markdown) in super::markdown::sections(&text) {
            if !names.contains(symbol.as_str()) {
                index.documentation_errors.push(format!(
                    "{}:{}: unknown or invalid documentation symbol '{symbol}'",
                    path.display(),
                    line + 1
                ));
                continue;
            }
            if !described.insert(symbol.clone()) {
                index.documentation_errors.push(format!(
                    "{}:{}: duplicate documentation for '{symbol}'",
                    path.display(),
                    line + 1
                ));
                duplicates.insert(symbol.clone());
            }
            index.documentation.push(Description {
                symbol,
                file,
                line,
                markdown,
            });
        }
    }
    index
        .documentation
        .retain(|description| !duplicates.contains(&description.symbol));
    Ok(())
}
