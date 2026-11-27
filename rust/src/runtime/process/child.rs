//! pidfd 观察退出而不回收主进程；终止进程组后才 wait，避免 PID 复用。
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open};
use std::{
    io,
    os::fd::OwnedFd,
    process::{ExitStatus, Stdio},
};
use tokio::{
    io::unix::AsyncFd,
    process::{ChildStderr, ChildStdin, ChildStdout, Command},
};

pub(crate) struct Child {
    child: tokio::process::Child,
    identity: AsyncFd<OwnedFd>,
    group: Pid,
    status: Option<ExitStatus>,
}

impl Child {
    pub async fn start(
        executable: &super::Executable,
        arguments: &[String],
        gpu: bool,
    ) -> io::Result<Self> {
        let mut command = Command::new(&executable.path);
        command.args(&executable.arguments);
        command.env_clear();
        if let Some(home) = &executable.python_home {
            command
                .env("PYTHONHOME", home)
                .env("PYTHONNOUSERSITE", "1")
                .env("PYTHONDONTWRITEBYTECODE", "1");
        }
        if gpu {
            // 只传递容器分配的设备选择，不继承应用秘密、PATH 或任意动态库搜索路径。
            for name in [
                "CUDA_VISIBLE_DEVICES",
                "NVIDIA_VISIBLE_DEVICES",
                "NVIDIA_DRIVER_CAPABILITIES",
                "ROCR_VISIBLE_DEVICES",
                "HIP_VISIBLE_DEVICES",
            ] {
                if let Some(value) = std::env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
        let mut child = command
            .args(arguments)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let group = Pid::from_raw(child.id().unwrap() as i32).unwrap();
        let identity = pidfd_open(group, PidfdFlags::empty())
            .map_err(io::Error::from)
            .and_then(AsyncFd::new);
        let identity = match identity {
            Ok(identity) => identity,
            Err(error) => {
                let stopped = kill(group);
                let waited = child.wait().await;
                return match stopped.and(waited.map(|_| ())) {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(io::Error::other(format!(
                        "{error}; process cleanup: {cleanup}"
                    ))),
                };
            }
        };
        Ok(Self {
            child,
            identity,
            group,
            status: None,
        })
    }

    pub fn pipes(&mut self) -> (ChildStdin, ChildStdout, ChildStderr) {
        (
            self.child.stdin.take().unwrap(),
            self.child.stdout.take().unwrap(),
            self.child.stderr.take().unwrap(),
        )
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let _ready = self.identity.readable().await?;
        self.stop().await?;
        Ok(self.status.unwrap())
    }

    pub async fn stop(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        let stopped = kill(self.group);
        let waited = self.child.wait().await;
        match waited {
            Ok(status) => {
                self.status = Some(status);
                stopped
            }
            Err(error) => match stopped {
                Ok(()) => Err(error),
                Err(stopped) => Err(io::Error::other(format!(
                    "{stopped}; reaping process: {error}"
                ))),
            },
        }
    }
}

fn kill(group: Pid) -> io::Result<()> {
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // 正常和取消路径都显式 stop 并报告错误；仅 panic 析构时无法异步等待。
        if self.status.is_none() {
            let _ = kill(self.group);
        }
    }
}
