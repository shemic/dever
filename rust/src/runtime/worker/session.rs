//! 会话串行处理调用；协议失败先回收进程，不重放已经开始的请求。
use super::*;
use crate::process::Child;
use protocol::{Channel, DEADLINE};

struct Worker {
    child: Child,
    channel: Channel,
    diagnostics: tokio::task::JoinHandle<io::Result<u64>>,
}
impl Worker {
    async fn start(
        executable: &crate::process::Executable,
        contract: &Contract,
    ) -> io::Result<Self> {
        let mut child =
            Child::start(executable, &[], contract.capabilities.contains(&"gpu")).await?;
        let (input, output, mut stderr) = child.pipes();
        // stderr 保留真实诊断，stdout 专用于协议；回收进程组后再等待日志管道结束。
        let diagnostics =
            tokio::spawn(
                async move { tokio::io::copy(&mut stderr, &mut tokio::io::stderr()).await },
            );
        Ok(Self {
            child,
            channel: Channel::new(input, output),
            diagnostics,
        })
    }
    async fn stop(mut self, graceful: bool) -> io::Result<()> {
        let shutdown = if graceful {
            tokio::time::timeout(DEADLINE, self.channel.shutdown())
                .await
                .map_err(io::Error::from)
                .and_then(|v| v)
        } else {
            Ok(())
        };
        let cleanup = self.child.stop().await;
        let diagnostics = self
            .diagnostics
            .await
            .map_err(io::Error::other)
            .and_then(|v| v.map(|_| ()));
        merge(merge(shutdown, cleanup), diagnostics)
    }
}
fn merge<T>(result: io::Result<T>, cleanup: io::Result<()>) -> io::Result<T> {
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
            "{error}; Worker cleanup: {cleanup}"
        ))),
    }
}

pub(super) async fn serve(
    executable: Arc<crate::process::Executable>,
    contract: &'static Contract,
    setting: Setting,
    mut requests: mpsc::Receiver<Request>,
    stopped: CancellationToken,
    generation: Arc<AtomicU64>,
) -> io::Result<()> {
    let mut worker: Option<Worker> = None;
    let mut starts = std::collections::VecDeque::new();
    let mut id = 0u64;
    let mut abandoned = Ok(());
    loop {
        let request = tokio::select! { biased; () = stopped.cancelled() => break, request = requests.recv() => request };
        let Some(mut request) = request else {
            break;
        };
        if request.result.is_closed() {
            continue;
        }
        if worker.is_none() {
            // 保留旧合同的十秒三次启动预算；只重启会话，不重放失败调用。
            let now = tokio::time::Instant::now();
            while starts
                .front()
                .is_some_and(|start| now.duration_since(*start).as_secs() >= 10)
            {
                starts.pop_front();
            }
            if starts.len() == 3 {
                let _ = request
                    .result
                    .send(Err(io::Error::other("Worker restart budget exhausted")));
                continue;
            }
            starts.push_back(now);
            match Worker::start(&executable, contract).await {
                Ok(started) => worker = Some(started),
                Err(error) => {
                    generation.fetch_add(1, Ordering::Release);
                    let _ = request.result.send(Err(error));
                    continue;
                }
            }
            let handshake = tokio::select! {
                biased;
                () = request.result.closed() => Err(io::Error::other("Worker caller cancelled")),
                () = stopped.cancelled() => Err(io::Error::other("Worker owner stopped")),
                result = tokio::time::timeout(DEADLINE, worker.as_mut().unwrap().channel.handshake(contract, &setting)) => result.map_err(io::Error::from).and_then(|v|v),
            };
            if let Err(error) = handshake {
                generation.fetch_add(1, Ordering::Release);
                let cleanup = worker.take().unwrap().stop(false).await;
                if request.result.is_closed() {
                    abandoned = merge(abandoned, cleanup);
                } else {
                    let _ = request.result.send(merge(Err(error), cleanup));
                }
                continue;
            }
            id = 0;
        }
        let Request {
            operation,
            payload,
            mut result,
            _turn,
            _tracking,
        } = request;
        let reply = match id.checked_add(1) {
            Some(next) => {
                id = next;
                exchange(
                    &mut worker.as_mut().unwrap().channel,
                    operation,
                    payload.as_str(),
                    &mut result,
                    id,
                    &stopped,
                )
                .await
            }
            None => Err(io::Error::other("Worker request id exhausted")),
        };
        match reply {
            Err(error) => {
                generation.fetch_add(1, Ordering::Release);
                let cleanup = worker.take().unwrap().stop(false).await;
                if result.is_closed() {
                    abandoned = merge(abandoned, cleanup);
                } else {
                    let _ = result.send(merge(Err(error), cleanup));
                }
            }
            Ok(reply) if !result.is_closed() => {
                let (accepted, acceptance) = oneshot::channel();
                let (settle, settled) = oneshot::channel();
                let _ = result.send(Ok(Response {
                    reply,
                    accepted,
                    settled,
                }));
                let valid = tokio::select! { biased; () = stopped.cancelled() => false, valid = acceptance => valid.unwrap_or(false) };
                let cleanup = if valid {
                    Ok(())
                } else {
                    generation.fetch_add(1, Ordering::Release);
                    worker.take().unwrap().stop(false).await
                };
                if let Err(cleanup) = settle.send(cleanup) {
                    abandoned = merge(abandoned, cleanup);
                }
            }
            Ok(_) => {}
        }
        // 每次真实结束才释放调用者的跟踪令牌与顺序许可；空闲会话不占子 Scope。
        drop(_turn);
        drop(_tracking);
    }
    match worker {
        Some(worker) => merge(abandoned, worker.stop(true).await),
        None => abandoned,
    }
}

async fn exchange(
    channel: &mut Channel,
    operation: &str,
    payload: &str,
    result: &mut oneshot::Sender<io::Result<Response>>,
    id: u64,
    stopped: &CancellationToken,
) -> io::Result<Reply> {
    // 固定协议头直接序列化，不为每次调用构造动态 JSON 树。
    #[derive(serde::Serialize)]
    struct Header<'a> {
        kind: &'static str,
        id: u64,
        operation: &'a str,
    }
    let mut header = serde_json::to_string(&Header {
        kind: "call",
        id,
        operation,
    })
    .map_err(io::Error::other)?;
    header.pop();
    header.push_str(",\"payload\":");
    channel.write(&header, payload, "}").await?;
    tokio::select! {
        biased;
        response = channel.response(id) => return response,
        () = result.closed() => {},
        () = stopped.cancelled() => {},
    }
    // codec 保留已经读取的半帧；取消后读完唯一终态，再允许下一次调用。
    tokio::time::timeout(DEADLINE, async {
        channel
            .send(&serde_json::json!({"kind":"cancel", "id":id}))
            .await?;
        channel.response(id).await
    })
    .await?
}
