//! 从真实路径确定组件、领域和角色；目录只提供源码身份，不提供运行权限。

mod api;
mod create;
pub(crate) mod external;
pub(crate) mod front;
mod standard;
pub(crate) mod web;
pub use create::create;

use crate::syntax::names;
use crate::syntax::{ast::Declaration, diagnostic::Diagnostic, lex, parse, source::Source};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) fn is_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("dv" | "dever")
    )
}

pub(crate) fn role_source_hint(role: &str, domain: &str) -> String {
    let directory = if role == "app" { "flow" } else { role };
    format!("move the source into {directory}/{domain}.dv")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Test,
    App,
    Domain,
    Model,
    Api,
    Port,
    Adapter,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::App => "app",
            Self::Domain => "domain",
            Self::Model => "data",
            Self::Api => "api",
            Self::Port => "port",
            Self::Adapter => "adapter",
        }
    }

    pub(crate) fn requires_directory(self) -> bool {
        matches!(self, Self::App | Self::Model)
    }

    pub(crate) fn source_topic(self, name: &str, domain: &str, path: &Path) -> Option<String> {
        if path.extension().is_some_and(|s| s == "dv")
            && (matches!(self, Self::Model | Self::Adapter)
                || self == Self::Api && path.parent().is_some_and(|p| p.ends_with("api")))
            && name == domain
        {
            return None;
        }
        self.file_topic(name).map(str::to_owned)
    }
    pub(crate) fn file_topic(self, name: &str) -> Option<&str> {
        match self {
            Self::Model if name == "main" => None,
            Self::Model | Self::Api | Self::Adapter => Some(name),
            _ => None,
        }
    }

    pub(crate) fn directory(value: &str) -> Option<Self> {
        match value {
            "flow" | "rule" | "loop" => Some(Self::App),
            other => Self::parse(other),
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "app" => Some(Self::App),
            "domain" => Some(Self::Domain),
            "data" => Some(Self::Model),
            "api" => Some(Self::Api),
            "port" => Some(Self::Port),
            "adapter" => Some(Self::Adapter),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Module {
    pub standalone: bool,
    pub component: String,
    pub domain: String,
    pub role: Role,
    pub topic: Option<String>,
}

impl Module {
    pub fn standalone() -> Self {
        Self {
            standalone: true,
            component: "main".into(),
            domain: "main".into(),
            role: Role::App,
            topic: None,
        }
    }

    pub fn identity(&self) -> String {
        let base = format!("{}.{}.{}", self.component, self.domain, self.role.name());
        match &self.topic {
            Some(topic) => format!("{base}.{topic}"),
            None => base,
        }
    }

    pub fn qualify(&self, name: &str) -> String {
        format!("{}.{name}", self.identity())
    }

    pub fn reference(&self, name: &str) -> String {
        let parts = name.split('.').collect::<Vec<_>>();
        match parts.as_slice() {
            [library, operation] if standard::root(library) => {
                format!("dever.{library}.app.{operation}")
            }
            ["dever", library, rest @ ..]
                if rest.first().is_some_and(|part| Role::parse(part).is_none()) =>
            {
                format!("dever.{library}.app.{}", rest.join("."))
            }
            [_] => self.qualify(name),
            [role, ..] if Role::parse(role).is_some() => {
                format!("{}.{}.{name}", self.component, self.domain)
            }
            [domain, operation] => format!("{}.{domain}.app.{operation}", self.component),
            [component, domain, operation] => format!("{component}.{domain}.app.{operation}"),
            _ => name.into(),
        }
    }

    pub fn same_domain(&self, other: &Self) -> bool {
        self.component == other.component && self.domain == other.domain
    }

    pub fn can_call(&self, target: &Self) -> bool {
        if target.bundled_library() {
            return true;
        }
        if !self.same_domain(target) {
            return matches!(self.role, Role::App | Role::Test) && target.role == Role::App;
        }
        match self.role {
            Role::Test => matches!(
                target.role,
                Role::App | Role::Domain | Role::Model | Role::Port | Role::Test
            ),
            Role::App => matches!(
                target.role,
                Role::App | Role::Domain | Role::Model | Role::Port
            ),
            Role::Domain => target.role == Role::Domain,
            Role::Adapter => target.role == Role::Adapter && self.topic == target.topic,
            Role::Api => matches!(target.role, Role::App | Role::Model),
            Role::Model | Role::Port => false,
        }
    }

    pub fn can_use_type(&self, target: &Self) -> bool {
        if target.bundled_library() {
            return true;
        }
        let local = self.same_domain(target);
        if local && self.role == target.role && self.topic == target.topic {
            return true;
        }
        if self.role == Role::Test {
            return target.role == Role::App
                || target.role == Role::Model
                || local && matches!(target.role, Role::Domain | Role::Port | Role::Test);
        }
        match (self.role, target.role) {
            (Role::App, Role::App | Role::Model) | (Role::Model, Role::Model) => true,
            (Role::App, Role::Domain | Role::Port)
            | (Role::Domain | Role::Model | Role::Port | Role::Adapter | Role::Api, Role::App)
            | (Role::Model, Role::Domain)
            | (Role::Adapter, Role::Port)
            | (Role::Api, Role::Model) => local,
            _ => false,
        }
    }

    pub fn can_use_private(&self, target: &Self) -> bool {
        self.same_domain(target)
            && ((self.role == target.role && self.topic == target.topic)
                || matches!(
                    (self.role, target.role),
                    (Role::App | Role::Test, Role::Model)
                        | (
                            Role::App | Role::Domain | Role::Model | Role::Test,
                            Role::Domain
                        )
                        | (Role::App | Role::Adapter | Role::Test, Role::Port)
                ))
    }

    pub fn bundled_library(&self) -> bool {
        self.component == "dever"
            && (standard::root(&self.domain) || standard::namespaced(&self.domain))
            && self.role == Role::App
    }
}

pub struct Project {
    loaded_libraries: BTreeSet<String>,
    pub(crate) application: bool,
    pub(crate) fronts: Vec<front::Front>,
    pub root: PathBuf,
    pub sources: Vec<Source>,
    pub modules: Vec<Module>,
    pub declarations: Vec<Declaration>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Project {
    pub(crate) fn setting_path(&self) -> PathBuf {
        let root = if self.root.is_file() {
            self.root.parent().unwrap()
        } else {
            &self.root
        };
        root.join("config/setting.json")
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let root = path.canonicalize()?;
        let mut files = Vec::new();
        let mut fronts = Vec::new();
        let module = root.join("module");
        let mut application = module.is_dir();
        if root.is_file() {
            if !is_source(&root) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a Dever source file",
                ));
            }
            files.push((root.clone(), Module::standalone()));
        } else if application {
            for component in directories(&module)? {
                if component.file_name().unwrap() == "dever" {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "dever is reserved for the bundled standard library",
                    ));
                }
                for domain in directories(&component)? {
                    if domain.file_name().unwrap() == "front" {
                        fronts.push(front::Front::Local(domain));
                        continue;
                    }
                    for entry in fs::read_dir(&domain)? {
                        let entry = entry?;
                        let path = entry.path();
                        let name =
                            path.file_stem()
                                .and_then(|name| name.to_str())
                                .ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "source path must be UTF-8",
                                    )
                                })?;
                        let Some(role) = Role::directory(name) else {
                            if name == "model" && (path.is_dir() || is_source(&path)) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    format!("{}: use the data/ source directory", path.display()),
                                ));
                            }
                            if is_source(&path) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "unknown source role",
                                ));
                            }
                            continue;
                        };
                        if entry.file_type()?.is_symlink() {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "source roles must not be symlinks",
                            ));
                        }
                        let module = Module {
                            standalone: false,
                            component: component.file_name().unwrap().to_str().unwrap().into(),
                            domain: domain.file_name().unwrap().to_str().unwrap().into(),
                            role,
                            topic: None,
                        };
                        if entry.file_type()?.is_dir() {
                            topics(&path, &module, &mut files)?;
                        } else if is_source(&path) {
                            if role.requires_directory()
                                || path.extension().is_some_and(|s| s == "dv")
                            {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    format!(
                                        "{}: {}",
                                        path.display(),
                                        role_source_hint(name, &module.domain)
                                    ),
                                ));
                            }
                            files.push((path, module));
                        }
                    }
                }
            }
        }
        if root.is_dir() {
            if let Some(sources) = super::package::sources(&root, &mut fronts)
                .map_err(|error| io::Error::other(error.to_string()))?
            {
                files.extend(sources);
                application = true;
            }
            if !application {
                for entry in fs::read_dir(&root)? {
                    let entry = entry?;
                    if !is_source(&entry.path()) {
                        continue;
                    }
                    if !entry.file_type()?.is_file() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "source files must be regular files",
                        ));
                    }
                    files.push((entry.path(), Module::standalone()));
                }
            }
        }
        files.sort_by(|left, right| left.0.cmp(&right.0));
        let mut project = Self {
            loaded_libraries: BTreeSet::new(),
            application,
            fronts,
            root,
            sources: Vec::new(),
            modules: Vec::new(),
            declarations: Vec::new(),
            diagnostics: Vec::new(),
        };
        let mut libraries = BTreeSet::new();
        for (path, module) in files {
            project.add_source(&path, module, &mut libraries)?;
        }
        standard::load(&mut project, libraries)?;
        external::expand(&mut project);
        Ok(project)
    }

    pub(crate) fn add_test(&mut self, path: &Path, module: Module) -> io::Result<()> {
        let mut libraries = BTreeSet::new();
        self.add_source(path, module, &mut libraries)?;
        standard::load(self, libraries)
    }

    fn add_source(
        &mut self,
        path: &Path,
        module: Module,
        libraries: &mut BTreeSet<String>,
    ) -> io::Result<()> {
        self.add_text(path, fs::read_to_string(path)?, module, libraries);
        Ok(())
    }

    pub(crate) fn stage_standard_sources(&self) -> Result<(), Box<dyn std::error::Error>> {
        if super::build::local::standard_root()?.is_some() {
            for (source, module) in self.sources.iter().zip(&self.modules) {
                if module.bundled_library() {
                    super::files::write(&source.path, source.text.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    fn add_text(
        &mut self,
        path: &Path,
        text: String,
        module: Module,
        libraries: &mut BTreeSet<String>,
    ) {
        let mut source = Source::new(self.sources.len(), path, text);
        let (tokens, diagnostics, comments) =
            lex::scan_with_diagnostics(&source, 0..source.text.len());
        source.comments = comments;
        self.diagnostics.extend(diagnostics);
        standard::references(&tokens, libraries);
        if tokens.iter().any(|token| matches!(&token.kind, crate::syntax::lex::token::Kind::Name(name) if name == "external")) { libraries.insert("process".into()); }
        let parsed = parse::parse(tokens);
        if parsed.declarations.iter().any(|d|matches!(d, Declaration::Rest { .. }) || matches!(d, Declaration::Http(entry) if entry.access == crate::syntax::ast::Access::Protected)) {libraries.insert("database".into());}
        self.declarations.extend(parsed.declarations);
        self.diagnostics.extend(parsed.diagnostics);
        self.sources.push(source);
        self.modules.push(module);
    }
}

fn directories(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if !entry.file_name().to_str().is_some_and(names::snake) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "component and domain directories require lower_snake_case",
                ));
            }
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn topics(path: &Path, module: &Module, files: &mut Vec<(PathBuf, Module)>) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if module.role != Role::Api {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "only API topics allow nested directories",
                ));
            }
            let mut child = module.clone();
            let part = path.file_name().and_then(|s| s.to_str()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "source path must be UTF-8")
            })?;
            child.topic = Some(match &module.topic {
                Some(prefix) => format!("{prefix}.{part}"),
                None => part.into(),
            });
            topics(&path, &child, files)?;
        } else if is_source(&path) {
            if entry.file_type()?.is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "source files must not be symlinks",
                ));
            }
            let mut module = module.clone();
            if matches!(module.role, Role::Model | Role::Api | Role::Adapter) {
                let name = path
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "source path must be UTF-8")
                    })?;
                module.topic = module
                    .role
                    .source_topic(name, &module.domain, &path)
                    .map(|name| match module.topic.take() {
                        Some(prefix) => format!("{prefix}.{name}"),
                        None => name,
                    });
            }
            files.push((path, module));
        }
    }
    Ok(())
}
