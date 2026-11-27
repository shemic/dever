//! 只在 lib install 中准备固定官方工具；run/build 不下载、不借用系统 Go。
use super::*;
use std::io::Read;

pub(super) const GO_VERSION: &str = "1.25.14";

pub(super) fn patchelf(install: bool) -> Result<PathBuf> {
    let (arch, digest, size) = match std::env::consts::ARCH {
        "x86_64" => (
            "x86_64",
            "ce84f2447fb7a8679e58bc54a20dc2b01b37b5802e12c57eece772a6f14bf3f0",
            457_219,
        ),
        "aarch64" => (
            "aarch64",
            "ae13e2effe077e829be759182396b931d8f85cfb9cfe9d49385516ea367ef7b2",
            451_702,
        ),
        _ => return Err("unsupported patchelf tool architecture".into()),
    };
    prepare(
        "patchelf",
        "0.18.0",
        arch,
        Release {
            url: format!(
                "https://github.com/NixOS/patchelf/releases/download/0.18.0/patchelf-0.18.0-{arch}.tar.gz"
            ),
            digest,
            size,
            binary: "bin/patchelf".into(),
        },
        install,
    )
}

pub(super) fn cache() -> Result<PathBuf> {
    crate::compiler::home()
}

pub(super) fn go(install: bool) -> Result<PathBuf> {
    let (arch, digest, size) = match std::env::consts::ARCH {
        "x86_64" => (
            "amd64",
            "a21ae5633a269bcd7e90cf767e48225633795e99d831742cbf3397064fee7712",
            59_909_419,
        ),
        "aarch64" => (
            "arm64",
            "9bf234ea70ffec9347fdf6b22ce4add51717d3386a38a441e8c8743fceb5eaee",
            57_360_344,
        ),
        _ => return Err("unsupported Go tool architecture".into()),
    };
    prepare(
        "go",
        GO_VERSION,
        arch,
        Release {
            url: format!("https://dl.google.com/go/go{GO_VERSION}.linux-{arch}.tar.gz"),
            digest,
            size,
            binary: "go/bin/go".into(),
        },
        install,
    )
}

pub(super) fn node(install: bool) -> Result<PathBuf> {
    let (arch, digest, size) = match std::env::consts::ARCH {
        "x86_64" => (
            "x64",
            "6e1db87ef58b8819e5d5402eff1536491b18edd8eb7bee5ef7897876e88dc5ff",
            58_088_022,
        ),
        "aarch64" => (
            "arm64",
            "724282c3b43aec998aa9527380465b45d229e021b58035f5f4f63095eabfe5d5",
            57_824_078,
        ),
        _ => return Err("unsupported Node tool architecture".into()),
    };
    let archive = format!("node-v24.21.0-linux-{arch}");
    prepare(
        "node",
        "24.21.0",
        arch,
        Release {
            url: format!("https://nodejs.org/dist/v24.21.0/{archive}.tar.gz"),
            digest,
            size,
            binary: format!("{archive}/bin/node"),
        },
        install,
    )
}

struct Release {
    url: String,
    digest: &'static str,
    size: u64,
    binary: String,
}

pub(super) fn uv(install: bool) -> Result<PathBuf> {
    let (arch, digest, size) = match std::env::consts::ARCH {
        "x86_64" => (
            "x86_64",
            "0a1ab27383c28ef1c041f85cbbc609d8e3752dfb4b238d2ad97b208a52232baf",
            22_244_801,
        ),
        "aarch64" => (
            "aarch64",
            "416984484783a357170c43f98e7d2d203f1fb595d6b3b95131513c53e50986ef",
            20_984_265,
        ),
        _ => return Err("unsupported uv tool architecture".into()),
    };
    let archive = format!("uv-{arch}-unknown-linux-gnu");
    prepare(
        "uv",
        "0.9.21",
        arch,
        Release {
            url: format!(
                "https://github.com/astral-sh/uv/releases/download/0.9.21/{archive}.tar.gz"
            ),
            digest,
            size,
            binary: format!("{archive}/uv"),
        },
        install,
    )
}

pub(super) fn uv_command(uv: &Path, directory: &Path, online: bool) -> Result<Command> {
    let mut command = Command::new(uv);
    command
        .arg("--no-config")
        .current_dir(directory)
        .env("UV_CACHE_DIR", cache()?.join("uv"))
        .env("UV_PYTHON_INSTALL_DIR", cache()?.join("tools/python"))
        .env(
            "UV_PYTHON_DOWNLOADS",
            if online { "manual" } else { "never" },
        )
        .env("UV_LINK_MODE", "copy");
    for key in [
        "UV_PROJECT",
        "UV_WORKING_DIR",
        "UV_PYTHON_INSTALL_MIRROR",
        "UV_PYTHON_DOWNLOADS_JSON_URL",
    ] {
        command.env_remove(key);
    }
    if !online {
        command.arg("--offline");
    }
    Ok(command)
}

pub(super) fn python(uv: &Path, directory: &Path, install: bool) -> Result<PathBuf> {
    if install {
        super::run(
            uv_command(uv, directory, true)?.args(["python", "install", "3.12.12", "--no-bin"]),
        )?;
    }
    let output = uv_command(uv, directory, false)?
        .args([
            "python",
            "find",
            "3.12.12",
            "--managed-python",
            "--no-project",
        ])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(PathBuf::from(String::from_utf8(output.stdout)?.trim()).canonicalize()?)
}

fn prepare(
    name: &str,
    version: &str,
    arch: &str,
    release: Release,
    install: bool,
) -> Result<PathBuf> {
    let Release {
        url,
        digest,
        size,
        binary,
    } = release;
    let root = cache()?.join("tools").join(name).join(version).join(arch);
    if root.join("archive.sha256").is_file() {
        if fs::read_to_string(root.join("archive.sha256"))? != digest {
            return Err(format!("{name} tool receipt differs from pinned release").into());
        }
        return Ok(root.join(&binary));
    }
    if !install {
        return Err(format!("{name} tool is not installed; run dever lib install").into());
    }
    let parent = root.parent().unwrap();
    fs::create_dir_all(parent)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join("install.lock"))?;
    guard.lock()?;
    // 锁外的命中是普通读取路径；锁内再次读取只处理并发安装者已经发布的结果。
    if root.is_dir() {
        if fs::read_to_string(root.join("archive.sha256"))? != digest {
            return Err(format!("{name} tool receipt mismatch").into());
        }
        return Ok(root.join(&binary));
    }
    let temporary = tempfile::Builder::new()
        .prefix(".tool-")
        .tempdir_in(parent)?;
    let archive = cache()?
        .join("tools/archives")
        .join(format!("{digest}.tar.gz"));
    let mut bytes = Vec::new();
    let downloaded = match fs::File::open(&archive) {
        Ok(file) => {
            file.take(size + 1).read_to_end(&mut bytes)?;
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let client = ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .https_only(true)
                    .timeout_global(Some(std::time::Duration::from_secs(300)))
                    .build(),
            );
            let mut response = client.get(&url).call()?;
            response
                .body_mut()
                .as_reader()
                .take(size + 1)
                .read_to_end(&mut bytes)?;
            true
        }
        Err(error) => return Err(error.into()),
    };
    if bytes.len() as u64 != size || sha(&bytes) != digest {
        return Err(format!("official {name} archive size or SHA-256 mismatch").into());
    }
    if downloaded {
        files::write(&archive, &bytes)?;
    }
    tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice())).unpack(temporary.path())?;
    fs::write(temporary.path().join("archive.sha256"), digest)?;
    fs::rename(temporary.path(), &root)?;
    Ok(root.join(&binary))
}

pub(super) fn command(tool: &Path, directory: &Path, online: bool) -> Result<Command> {
    let cache = cache()?.join("go");
    let mut command = Command::new(tool);
    command
        .current_dir(directory)
        .env("GOROOT", tool.parent().unwrap().parent().unwrap())
        .env("GOOS", "linux")
        .env(
            "GOARCH",
            if std::env::consts::ARCH == "x86_64" {
                "amd64"
            } else {
                "arm64"
            },
        )
        .env("GOTOOLCHAIN", "local")
        .env("GOWORK", "off")
        .env("GOENV", "off")
        .env("CGO_ENABLED", "0")
        .env("GOFLAGS", "")
        .env("GOPATH", cache.join("path"))
        .env("GOMODCACHE", cache.join("modules"))
        .env("GOCACHE", cache.join("build"))
        .env(
            "GOPROXY",
            if online {
                "https://proxy.golang.org"
            } else {
                "off"
            },
        )
        .env("GOSUMDB", "sum.golang.org");
    Ok(command)
}
