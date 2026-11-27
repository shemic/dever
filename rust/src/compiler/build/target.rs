//! 构建目标独立于宿主；Cargo 负责目标标准库、链接器及交叉缓存。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    LinuxX86_64,
    LinuxAarch64,
}

impl Target {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "linux-x86_64" => Ok(Self::LinuxX86_64),
            "linux-aarch64" => Ok(Self::LinuxAarch64),
            _ => Err(format!(
                "unsupported build target {value}; expected linux-x86_64 or linux-aarch64"
            )),
        }
    }

    pub fn host() -> Result<Self, String> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Ok(Self::LinuxX86_64),
            ("linux", "aarch64") => Ok(Self::LinuxAarch64),
            _ => Err("Dever requires a Linux x86_64 or aarch64 host".into()),
        }
    }

    pub fn arch(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64",
            Self::LinuxAarch64 => "aarch64",
        }
    }

    pub fn triple(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64-unknown-linux-gnu",
            Self::LinuxAarch64 => "aarch64-unknown-linux-gnu",
        }
    }

    pub(crate) fn machine(self) -> u16 {
        match self {
            Self::LinuxX86_64 => goblin::elf::header::EM_X86_64,
            Self::LinuxAarch64 => goblin::elf::header::EM_AARCH64,
        }
    }
}
