//! 稳定项目身份、内容未变不写与官方 Cargo 增量构建；源码摘要不进入包名。

mod cargo;
mod external;
mod files;
pub(crate) mod local;
pub use local::write_licenses;
mod target;
pub use target::Target;

use super::{
    check::ownership,
    emit,
    model::Program,
    project::{Project, front, web},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy)]
pub enum Profile {
    Dev,
    Release,
}

impl Profile {
    pub fn directory(self) -> &'static str {
        match self {
            Self::Dev => "debug",
            Self::Release => "release",
        }
    }
}

pub struct Artifact {
    pub binary: PathBuf,
    pub directory: PathBuf,
    storage: ArtifactStorage,
}

enum ArtifactStorage {
    Cached { _lock: File },
    Temporary { _directory: tempfile::TempDir },
}

impl Artifact {
    pub fn publish(&self, output: &Path) -> Result<()> {
        let mut source = File::open(&self.binary)?;
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)?;
        let result = io::copy(&mut source, &mut destination)
            .and_then(|_| destination.set_permissions(source.metadata()?.permissions()))
            .and_then(|()| destination.sync_all());
        if let Err(error) = result {
            fs::remove_file(output)
                .map_err(|cleanup| format!("{error}; removing incomplete output: {cleanup}"))?;
            return Err(error.into());
        }
        Ok(())
    }

    pub fn run(self, arguments: &[String]) -> Result<std::process::ExitStatus> {
        let mut child = Command::new(&self.binary).args(arguments).spawn()?;
        drop(self.storage);
        Ok(child.wait()?)
    }
}

pub fn build(
    project: &Project,
    program: &Program,
    entry: &str,
    profile: Profile,
    target: Option<Target>,
) -> Result<Artifact> {
    project.check_api(program)?;
    let _lock = front::build_lock(project)?;
    let assets = front::prepare(project, &project.setting_path(), front::Mode::Build)?;
    build_native(project, program, entry, profile, target, &assets)
}

pub fn run(
    project: &Project,
    program: &Program,
    entry: &str,
    profile: Profile,
    mut arguments: Vec<String>,
) -> Result<std::process::ExitStatus> {
    project.check_api(program)?;
    let explicit_config = arguments.first().is_some_and(|value| value == "--config");
    let config = if explicit_config {
        PathBuf::from(arguments.get(1).ok_or("--config requires a path")?)
    } else {
        project.setting_path()
    };
    let assets = front::prepare(project, &config, front::Mode::Run)?;
    if !explicit_config && (program.has_config() || !assets.is_empty()) {
        arguments.splice(
            0..0,
            ["--config".into(), config.to_string_lossy().into_owned()],
        );
    }
    build_native(project, program, entry, profile, None, &assets)?.run(&arguments)
}

fn build_native(
    project: &Project,
    program: &Program,
    entry: &str,
    profile: Profile,
    target: Option<Target>,
    assets: &[web::Asset],
) -> Result<Artifact> {
    let web = !assets.is_empty();
    let decisions = ownership::analyze(program);
    let mut generated = emit::emit_with_web(program, &decisions, &project.sources, web);
    if web {
        generated.insert("web.rs".into(), web::emit(assets));
        generated
            .get_mut("main.rs")
            .unwrap()
            .text
            .push_str("include!(\"web.rs\");\n");
    }
    let main = if program.commands.is_empty()
        && program.jobs.is_empty()
        && program.http.is_empty()
        && !web
    {
        emit::application::standalone(program, entry)?
    } else {
        if entry != "main" {
            return Err("application entry is selected by command binding".into());
        }
        emit::application::emit_with_web(program, &decisions, web)
    };
    generated.get_mut("main.rs").unwrap().text.push_str(&main);
    compile(&project.root, program, &generated, profile, project, target)
}

pub fn compile(
    identity: &Path,
    program: &Program,
    generated: &BTreeMap<String, emit::Generated>,
    profile: Profile,
    project: &Project,
    target: Option<Target>,
) -> Result<Artifact> {
    let sources = &project.sources;
    let target = target.unwrap_or(Target::host()?);
    if let Some(image) = local::Image::open()? {
        return image.compile(project, program, generated, profile, target);
    }
    let root = crate::compiler::root()?.join("rust");
    let identity = identity.canonicalize()?;
    let digest = Sha256::digest(identity.as_os_str().as_encoded_bytes());
    let name = format!("dever-program-{digest:x}");
    let directory = root
        .join("target/generated")
        .join(&name)
        .join(target.arch());
    fs::create_dir_all(&directory)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("build.lock"))?;
    lock.lock()?;
    let assets = external::prepare(&project.root, &directory, program, sources, target)?;
    let mut features = String::from("\"wire\"");
    let tls = program.uses_tls();
    let http = program.uses_http();
    let web = generated.contains_key("web.rs");
    let database_setup = program.database_setup(web);
    for (enabled, name) in [
        (assets.commands, "process"),
        (assets.workers, "worker"),
        (
            program.functions.iter().any(|f| {
                f.signature
                    .inputs
                    .iter()
                    .any(|f| f.kind == crate::compiler::model::Type::Upload)
            }),
            "upload",
        ),
        (program.stages_files(), "stored-bytes"),
        (program.testing, "testing"),
        (
            !program.http.is_empty()
                || web
                || program
                    .functions
                    .iter()
                    .any(|f| f.effects.session || f.effects.request),
            "api",
        ),
        (program.uses_database(), "database"),
        (
            database_setup || program.functions.iter().any(|f| f.effects.identity),
            "auth",
        ),
        (!program.jobs.is_empty(), "job"),
        (database_setup, "postgres"),
        (tls, "tls"),
        (http, "http"),
        (!tls && !http && program.uses_network(), "net"),
    ] {
        if enabled {
            write!(features, ", {name:?}").unwrap();
        }
    }
    let manifest = format!(
        "[package]\nname = {name:?}\nversion = \"0.0.1\"\nedition = \"2024\"\n[workspace]\n[[bin]]\nname = {name:?}\npath = \"main.rs\"\n[dependencies]\ndever-runtime = {{ path = {:?}, features = [{features}] }}\n[profile.dev]\ndebug = 0\nincremental = true\noverflow-checks = true\n[profile.release]\nlto = \"fat\"\ncodegen-units = 1\noverflow-checks = true\nstrip = \"symbols\"\n",
        root.join("src/runtime")
    );
    let manifest_changed = super::files::write(&directory.join("Cargo.toml"), manifest.as_bytes())?;
    files::stage(&directory, generated, sources, &assets.source)?;
    cargo::prepare_lock(&root, &directory, manifest_changed)?;
    let output = root.join("target/programs");
    cargo::build(&directory, &output, profile, generated, sources, target)?;
    let output = if target == Target::host()? {
        output
    } else {
        output.join(target.triple())
    };
    Ok(Artifact {
        binary: output.join(profile.directory()).join(name),
        directory,
        storage: ArtifactStorage::Cached { _lock: lock },
    })
}
