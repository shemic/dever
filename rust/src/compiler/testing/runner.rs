//! 用例只运行自己的二进制与临时 SQLite；超时终止本用例，后续用例继续。
use super::*;
use std::{
    process::{Child, Command, ExitStatus, Stdio},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub(super) fn execute(
    artifact: build::Artifact,
    program: &Program,
    project: &Project,
    timeout: Duration,
) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let root = std::env::temp_dir().join(format!("dever-test-{}-{stamp}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        fs::create_dir(root.join("data"))?;
        fs::create_dir(root.join("config"))?;
        let settings = root.join("config/setting.json");
        fs::write(&settings, super::settings::configuration(program, project)?)?;
        let stdout = fs::File::create(root.join("stdout"))?;
        let stderr = fs::File::create(root.join("stderr"))?;
        let mut command = Command::new(&artifact.binary);
        command
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        if program.has_config() {
            command.arg("--config").arg(&settings);
        }
        let mut child = command.spawn()?;
        let status = wait(&mut child, timeout);
        if status.as_ref().is_ok_and(|s| s.success()) {
            return Ok(());
        }
        let reason = fs::read_to_string(root.join("stderr"))?;
        let stdout = fs::read_to_string(root.join("stdout"))?;
        Err(format!(
            "{}\n{stdout}{reason}",
            status.map_or_else(
                |error| error.to_string(),
                |s| format!("test process exited {s}")
            )
        )
        .into())
    })();
    let cleanup = fs::remove_dir_all(&root);
    match (result, cleanup) {
        (result, Ok(())) => result,
        (Ok(()), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; removing test directory: {cleanup}").into())
        }
    }
}

fn wait(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    let start = Instant::now();
    let error: Box<dyn std::error::Error> = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Err(error) => break error.into(),
            Ok(None) if start.elapsed() >= timeout => break "test timed out".into(),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    // 查询进程状态失败也要回收；保留原错和回收错误，不在删除临时库后留下运行中的用例。
    let killed = child.kill();
    let reaped = child.wait();
    match (killed, reaped) {
        (Ok(()), Ok(_)) => Err(error),
        (killed, reaped) => Err(format!(
            "{error}; terminating test: {killed:?}; waiting for test: {reaped:?}"
        )
        .into()),
    }
}
