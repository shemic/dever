//! 一次调用拥有进程组；Tokio 驱动管道，取消后的等待仍归创建它的 Scope。
use crate::{Bytes, task::Scope};
use std::{
    io,
    os::unix::process::ExitStatusExt,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::oneshot,
};

mod child;
pub(crate) use child::Child;
pub(crate) mod image;
pub use image::{Executable, Image, image};

#[derive(Clone, Copy)]
pub struct Limits {
    pub timeout_ms: u64,
    pub output_limit: usize,
}

#[derive(Debug)]
pub struct Output {
    pub code: i64,
    pub stdout: Bytes,
    pub stderr: Bytes,
}

pub async fn run(
    scope: &Scope,
    executable: &Executable,
    args: &[String],
    input: Option<&Bytes>,
    limits: Limits,
) -> io::Result<Output> {
    if !(1..=3_600_000).contains(&limits.timeout_ms)
        || !(1..=8_388_608).contains(&limits.output_limit)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command limits are out of range",
        ));
    }
    if args
        .iter()
        .try_fold(0usize, |total, arg| total.checked_add(arg.len() + 1))
        .is_none_or(|n| n > 65_536)
        || input.is_some_and(|value| value.len() > 8_388_608)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command arguments or stdin exceed limits",
        ));
    }
    // Command 直接处理 argv 并拒绝 NUL，不通过 shell，也不复制已消费的参数列表。
    let permit = scope
        .admission()
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    let mut child = Child::start(executable, args, false).await?;
    let input = input.cloned();
    let (mut sender, receiver) = oneshot::channel();
    scope.track_resource(async move {
        let _permit = permit;
        let result = tokio::select! {
            biased;
            () = sender.closed() => Err(io::Error::new(io::ErrorKind::Interrupted, "command caller cancelled")),
            result = tokio::time::timeout(Duration::from_millis(limits.timeout_ms), exchange(&mut child, input.as_ref(), limits.output_limit)) => {
                result.unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out")))
            }
        };
        // 正常返回也不留下后代进程；不存在的组已经退出，不是清理失败。
        let cleanup = child.stop().await;
        match (result, cleanup) {
            (result, Ok(())) => { let _ = sender.send(result); }
            (result, Err(cleanup)) => {
                let message = match &result { Ok(_) => cleanup.to_string(), Err(error) => format!("{error}; process cleanup: {cleanup}") };
                if sender.send(Err(io::Error::other(message))).is_err() {
                    std::panic::panic_any(cleanup);
                }
            }
        }
    });
    receiver.await.map_err(io::Error::other)?
}

async fn exchange(child: &mut Child, input: Option<&Bytes>, limit: usize) -> io::Result<Output> {
    let (mut stdin, stdout, stderr) = child.pipes();
    // 合并预算直接借用同一个计数器；不为两个读取 future 各自分配 Arc。
    let used = AtomicUsize::new(0usize);
    let write = async {
        let result = match input {
            Some(bytes) => stdin.write_all(bytes).await,
            None => Ok(()),
        };
        drop(stdin);
        match result {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            result => result,
        }
    };
    let (_, stdout, stderr, status) = tokio::try_join!(
        write,
        read(stdout, &used, limit),
        read(stderr, &used, limit),
        child.wait()
    )?;
    Ok(Output {
        code: status
            .code()
            .map(i64::from)
            .unwrap_or_else(|| 128 + i64::from(status.signal().unwrap())),
        stdout,
        stderr,
    })
}

async fn read(
    mut pipe: impl AsyncRead + Unpin,
    used: &AtomicUsize,
    limit: usize,
) -> io::Result<Bytes> {
    let mut result = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let count = pipe.read(&mut buffer).await?;
        if count == 0 {
            return Ok(result.into());
        }
        let total = used.fetch_add(count, Ordering::Relaxed) + count;
        if total > limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "command output exceeds combined limit",
            ));
        }
        result.extend_from_slice(&buffer[..count]);
    }
}
