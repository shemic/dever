//! 外部资产只从所属领域读取；ELF 解析交给 Goblin，错误在构建边界报告。
use crate::syntax::source::Source;
use std::path::PathBuf;

pub(crate) fn path(source: &Source, entry: &str) -> PathBuf {
    let parent = source.path.parent().unwrap();
    let domain = if parent.file_name().is_some_and(|name| name == "adapter") {
        parent.parent().unwrap()
    } else {
        parent
    };
    domain.join(entry)
}

/// 资产身份只取声明路径，内容变化由 Cargo 的 include_bytes 依赖重新编译。
pub(crate) fn symbol(source: &Source, entry: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut identity = Sha256::new();
    identity.update(source.path.as_os_str().as_encoded_bytes());
    identity.update([0]);
    identity.update(entry.as_bytes());
    format!("IMAGE_{:x}", identity.finalize())
}

/// 外部声明按真实 Port 展开具体实现；源码仍只保留一条 external，不复制业务签名。
pub(super) fn expand(project: &mut super::Project) {
    use crate::syntax::{ast, diagnostic::Diagnostic};
    let mut implementations = Vec::new();
    for declaration in &project.declarations {
        let ast::Declaration::External {
            ecosystem,
            entry,
            files,
            libraries,
            capabilities,
            span,
        } = declaration
        else {
            continue;
        };
        let module = &project.modules[span.source];
        if module.role != super::Role::Adapter
            || project.declarations.iter().any(|other| {
                other.span().source == span.source
                    && !std::ptr::eq(other, declaration)
                    && !matches!(other, ast::Declaration::AdapterSetting(_))
            })
        {
            project.diagnostics.push(Diagnostic::new(
                "C003",
                "external Adapter contains one external declaration and optional setting",
                *span,
            ));
            continue;
        }
        let mut count = 0;
        for contract in &project.declarations {
            let ast::Declaration::Function(contract) = contract else {
                continue;
            };
            if !matches!(contract.body, ast::Body::Contract)
                || project.modules[contract.span.source].role != super::Role::Port
                || !module.same_domain(&project.modules[contract.span.source])
            {
                continue;
            }
            let mut implementation = contract.clone();
            implementation.name = format!("port.{}", contract.name);
            implementation.span = *span;
            implementation.fails = None;
            implementation.body = ast::Body::Worker {
                files: files.clone(),
                ecosystem: ecosystem.clone(),
                entry: entry.clone(),
                libraries: libraries.clone(),
                capabilities: capabilities.clone(),
            };
            implementations.push(ast::Declaration::Function(implementation));
            count += 1;
        }
        if count == 0 {
            project.diagnostics.push(Diagnostic::new(
                "C004",
                "external requires a nonempty Port in its domain",
                *span,
            ));
        }
    }
    project.declarations.extend(implementations);
}
