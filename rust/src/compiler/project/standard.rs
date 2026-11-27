//! 标准库随工具源码提供；只加载实际引用的库，沿用普通调用、错误和导航分析。

use super::*;
use crate::syntax::lex::token::{Kind, Token};
use std::collections::BTreeSet;

pub(super) fn root(name: &str) -> bool {
    matches!(name, "text" | "int" | "float" | "decimal" | "math" | "uuid")
}

pub(super) fn namespaced(name: &str) -> bool {
    matches!(
        name,
        "storage"
            | "api"
            | "auth"
            | "database"
            | "bytes"
            | "json"
            | "time"
            | "crypto"
            | "task"
            | "io"
            | "process"
            | "net"
            | "tls"
            | "http"
            | "sse"
            | "websocket"
            | "id"
    )
}

pub(super) fn references(tokens: &[Token], libraries: &mut BTreeSet<String>) {
    if tokens
        .iter()
        .any(|token| matches!(&token.kind, Kind::Name(name) if matches!(name.as_str(), "job" | "enqueue" | "enqueueAt")))
    {
        libraries.insert("database".into());
    }
    if tokens.windows(5).any(|w| matches!((&w[0].kind, &w[1].kind, &w[2].kind, &w[3].kind, &w[4].kind),
        (Kind::Name(d), Kind::Symbol("."), Kind::Name(s), Kind::Symbol("."), Kind::Name(f)) if d == "dever" && s == "storage" && f == "putBytes")) {
        libraries.insert("storage/bytes".into());
    }
    for window in tokens.windows(3) {
        if let [
            Token {
                kind: Kind::Name(component),
                ..
            },
            Token {
                kind: Kind::Symbol("."),
                ..
            },
            Token {
                kind: Kind::Name(library),
                ..
            },
        ] = window
        {
            if component == "data" {
                libraries.insert("database".into());
            } else if component == "dever" && namespaced(library) {
                libraries.insert(library.clone());
            } else if root(component) {
                libraries.insert(component.clone());
            }
        }
    }
}

pub(super) fn load(project: &mut Project, mut libraries: BTreeSet<String>) -> io::Result<()> {
    let embedded = super::super::build::local::standard_root()?;
    let root = match &embedded {
        Some(path) => path.clone(),
        None => crate::compiler::root()?.join("lib"),
    };
    while let Some(library) = libraries.pop_first() {
        if !project.loaded_libraries.insert(library.clone()) {
            continue;
        }
        if library == "api" {
            libraries.insert("auth".into());
        }
        if matches!(library.as_str(), "auth" | "storage/bytes") {
            libraries.insert("database".into());
        }
        if library == "json" {
            add(
                project,
                &root,
                "dever/json/value.dv",
                embedded.is_some(),
                Module {
                    standalone: false,
                    component: "dever".into(),
                    domain: "json".into(),
                    role: Role::App,
                    topic: Some("value".into()),
                },
                &mut libraries,
            )?;
        }
        let relative = if self::root(&library) {
            format!("{library}.dv")
        } else {
            format!("dever/{library}.dv")
        };
        add(
            project,
            &root,
            &relative,
            embedded.is_some(),
            Module {
                standalone: false,
                component: "dever".into(),
                domain: library.split('/').next().unwrap().to_owned(),
                role: Role::App,
                topic: None,
            },
            &mut libraries,
        )?;
    }
    Ok(())
}

fn add(
    project: &mut Project,
    root: &Path,
    relative: &str,
    embedded: bool,
    module: Module,
    libraries: &mut BTreeSet<String>,
) -> io::Result<()> {
    let path = root.join(relative);
    if embedded {
        project.add_text(&path, builtin(relative).to_owned(), module, libraries);
        Ok(())
    } else {
        project.add_source(&path.canonicalize()?, module, libraries)
    }
}

fn builtin(path: &str) -> &'static str {
    macro_rules! files {
        ($($name:literal),* $(,)?) => {
            match path {
                $($name => include_str!(concat!("../../../../lib/", $name)),)*
                _ => unreachable!("unknown standard library {path}"),
            }
        };
    }
    files!(
        "decimal.dv",
        "float.dv",
        "int.dv",
        "math.dv",
        "text.dv",
        "uuid.dv",
        "dever/api.dv",
        "dever/auth.dv",
        "dever/bytes.dv",
        "dever/crypto.dv",
        "dever/database.dv",
        "dever/http.dv",
        "dever/id.dv",
        "dever/io.dv",
        "dever/json.dv",
        "dever/json/value.dv",
        "dever/net.dv",
        "dever/process.dv",
        "dever/sse.dv",
        "dever/storage.dv",
        "dever/storage/bytes.dv",
        "dever/task.dv",
        "dever/time.dv",
        "dever/tls.dv",
        "dever/websocket.dv",
    )
}
