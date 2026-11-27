use super::{Artifact, ArtifactStorage, Profile, Result, Target, emit, external, files};
use crate::compiler::{home, model::Program, project::Project};
use lzma_rust2::XzReader;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom},
    os::{fd::AsRawFd, unix::fs::symlink},
    path::{Component, Path, PathBuf},
    process::Command,
};

const FOOTER: &[u8; 8] = b"DVRLOC01";
const LICENSES: &str = "THIRD-PARTY.txt";
const LOADER: &str = "/lib64/ld-linux-x86-64.so.2";

pub(super) struct Image {
    file: File,
    length: u64,
}

impl Image {
    pub(super) fn open() -> io::Result<Option<Self>> {
        let mut file = File::open("/proc/self/exe")?;
        let size = file.seek(SeekFrom::End(-16))?;
        let mut footer = [0; 16];
        file.read_exact(&mut footer)?;
        if &footer[8..] != FOOTER {
            return Ok(None);
        }
        let length = u64::from_le_bytes(footer[..8].try_into().unwrap());
        let start = size.checked_sub(length).ok_or_else(invalid_image)?;
        file.seek(SeekFrom::Start(start))?;
        Ok(Some(Self { file, length }))
    }

    fn archive(self) -> tar::Archive<impl Read> {
        let compressed = BufReader::new(self.file.take(self.length));
        tar::Archive::new(XzReader::new(compressed, false))
    }

    fn memory_files(self, directory: &Path) -> io::Result<Vec<File>> {
        let mut archive = self.archive();
        let mut files = Vec::new();
        for entry in archive.entries()? {
            let mut entry = entry?;
            let path = entry.path()?.into_owned();
            if path == Path::new(LICENSES) {
                continue;
            }
            if !entry.header().entry_type().is_file()
                || !path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                return Err(invalid_image());
            }
            let mut file = File::from(memfd_create("dever-build", MemfdFlags::ALLOW_SEALING)?);
            io::copy(&mut entry, &mut file)?;
            fcntl_add_seals(
                &file,
                SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
            )?;
            let resource = directory.join(path);
            fs::create_dir_all(resource.parent().unwrap())?;
            symlink(format!("/proc/self/fd/{}", file.as_raw_fd()), resource)?;
            files.push(file);
        }
        io::copy(&mut archive.into_inner(), &mut io::sink())?;
        Ok(files)
    }

    pub(super) fn compile(
        self,
        project: &Project,
        program: &Program,
        generated: &BTreeMap<String, emit::Generated>,
        profile: Profile,
        target: Target,
    ) -> Result<Artifact> {
        if target != Target::LinuxX86_64 || target != Target::host()? {
            return Err("this dever executable builds for Linux x86_64".into());
        }
        let work = tempfile::Builder::new().prefix("dever-build-").tempdir()?;
        let directory = work.path().canonicalize()?;
        let assets =
            external::prepare(&project.root, &directory, program, &project.sources, target)?;
        files::stage(&directory, generated, &project.sources, &assets.source)?;
        let image = directory.join("tool");
        let handles = self.memory_files(&image)?;
        let binary = directory.join("application");
        let output = command(&image, profile)?
            .current_dir(&directory)
            .arg("--error-format=json")
            .arg("main.rs")
            .arg("-o")
            .arg(&binary)
            .output()?;
        drop(handles);
        if !output.status.success() {
            let mut diagnostics = String::new();
            for line in String::from_utf8_lossy(&output.stderr).lines() {
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(event) => {
                        files::diagnostic(&event, generated, &project.sources, &mut diagnostics)
                    }
                    Err(_) => {
                        diagnostics.push_str(line);
                        diagnostics.push('\n');
                    }
                }
            }
            return Err(format!("native build failed ({}):\n{diagnostics}", output.status).into());
        }
        Ok(Artifact {
            binary,
            directory,
            storage: ArtifactStorage::Temporary { _directory: work },
        })
    }
}

pub fn write_licenses(output: &mut impl io::Write) -> Result<()> {
    let mut archive = Image::open()?
        .ok_or("this dever executable has no embedded distribution notices")?
        .archive();
    let mut entry = archive.entries()?.next().ok_or_else(invalid_image)??;
    if entry.path()? != Path::new(LICENSES) {
        return Err(invalid_image().into());
    }
    io::copy(&mut entry, output)?;
    Ok(())
}

fn invalid_image() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid embedded Dever build resources",
    )
}

fn command(image: &Path, profile: Profile) -> io::Result<Command> {
    let backend = fs::read_link(image.join("lib/backend"))?;
    let zlib = fs::read_link(image.join("lib/zlib"))?;
    let engine = fs::read_link(image.join("lib/engine"))?;
    let mut preload = backend.into_os_string();
    preload.push(":");
    preload.push(zlib);
    let mut command = Command::new(LOADER);
    command
        .env("LD_PRELOAD", preload)
        .env("RUST_MIN_STACK", "16777216")
        .arg("--preload")
        .arg(engine)
        .arg(image.join("bin/compile"))
        .args([
            "--edition=2024",
            "--crate-name",
            "dever_application",
            "--sysroot",
        ])
        .arg(image.join("sysroot"))
        .arg("--extern")
        .arg(format!(
            "dever_runtime={}/crates/libdever_runtime.rlib",
            image.display()
        ))
        .args(["-C", "overflow-checks=yes", "-C", "linker-flavor=ld.lld"])
        .arg(format!("-Clinker={}/bin/link", image.display()))
        .arg(format!("-Ldependency={}/crates", image.display()))
        .arg(format!("-Lnative={}/crt", image.display()))
        .arg(format!("-Lnative={}/native", image.display()))
        .args([
            "-Clink-arg=--dynamic-linker",
            &format!("-Clink-arg={LOADER}"),
        ]);
    for name in ["Scrt1.o", "crti.o", "libc_nonshared.a", "crtn.o"] {
        command.arg(format!("-Clink-arg={}/crt/{name}", image.display()));
    }
    if matches!(profile, Profile::Release) {
        command.args([
            "-Copt-level=3",
            "-Clto=fat",
            "-Ccodegen-units=1",
            "-Cstrip=symbols",
        ]);
    }
    Ok(command)
}

pub(crate) fn standard_root() -> io::Result<Option<PathBuf>> {
    Image::open()?
        .map(|_| {
            home()
                .map(|path| path.join("standard").join(env!("CARGO_PKG_VERSION")))
                .map_err(|error| io::Error::other(error.to_string()))
        })
        .transpose()
}
