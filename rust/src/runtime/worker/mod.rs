//! Worker 按根入口复用会话；每次请求的取消和排空归实际调用它的 Scope。
mod protocol;
mod session;
use crate::task::Scope;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

pub struct Contract {
    pub port: &'static str,
    pub schema: &'static str,
    pub adapter: &'static str,
    pub capabilities: &'static [&'static str],
    pub operations: &'static [&'static str],
}

pub enum Reply {
    Result(String),
    Error { identity: String, payload: String },
}

pub struct Response {
    pub reply: Reply,
    accepted: oneshot::Sender<bool>,
    settled: oneshot::Receiver<io::Result<()>>,
}
impl Response {
    /// 具体输出的解码属于编译生成边界；非法响应先关闭会话，再报告原始错误。
    pub async fn finish<T>(self, decoded: Result<T, String>) -> Result<T, String> {
        let _ = self.accepted.send(decoded.is_ok());
        let cleanup = self
            .settled
            .await
            .map_err(|e| e.to_string())
            .and_then(|result| result.map_err(|e| e.to_string()));
        match (decoded, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => Err(format!("{error}; Worker cleanup: {cleanup}")),
        }
    }
}

struct Request {
    operation: &'static str,
    payload: crate::wire::json::Json,
    result: oneshot::Sender<io::Result<Response>>,
    _turn: OwnedSemaphorePermit,
    _tracking: TaskTrackerToken,
}
struct Connection {
    generation: Arc<AtomicU64>,
    send: mpsc::Sender<Request>,
    turn: Arc<Semaphore>,
}
pub(crate) struct Registry {
    connections: Mutex<BTreeMap<&'static str, Arc<Connection>>>,
    stop: CancellationToken,
    tasks: TaskTracker,
    errors: Arc<Mutex<Vec<io::Error>>>,
}
impl Registry {
    pub(crate) fn new() -> Self {
        Self {
            connections: Mutex::new(BTreeMap::new()),
            stop: CancellationToken::new(),
            tasks: TaskTracker::new(),
            errors: Arc::new(Mutex::new(Vec::new())),
        }
    }
    pub(crate) async fn close(&self) -> Vec<io::Error> {
        self.stop.cancel();
        self.connections.lock().unwrap().clear();
        self.tasks.close();
        self.tasks.wait().await;
        std::mem::take(&mut *self.errors.lock().unwrap())
    }
}

pub async fn call(
    scope: &Scope,
    executable: &Arc<crate::process::Executable>,
    contract: &'static Contract,
    setting: impl FnOnce() -> Result<crate::wire::json::Json, String>,
    operation: &'static str,
    payload: crate::wire::json::Json,
) -> io::Result<Response> {
    budget(payload.literal_shape(), 4)?;
    let registry = scope.external();
    let connection = {
        let mut connections = registry.connections.lock().unwrap();
        if registry.stop.is_cancelled() {
            return Err(io::Error::other("Worker owner stopped"));
        }
        if let Some(connection) = connections.get(contract.schema) {
            connection.clone()
        } else {
            let permit = scope
                .admission()
                .map_err(|e| io::Error::other(format!("Worker admission: {e:?}")))?;
            let setting = setting().map_err(io::Error::other)?;
            let setting = Setting {
                shape: setting.literal_shape(),
                text: zeroize::Zeroizing::new(setting.into_text()),
            };
            let (send, receive) = mpsc::channel(1);
            let generation = Arc::new(AtomicU64::new(0));
            let connection = Arc::new(Connection {
                generation: generation.clone(),
                send,
                turn: Arc::new(Semaphore::new(1)),
            });
            let stopped = registry.stop.child_token();
            let errors = registry.errors.clone();
            let executable = executable.clone();
            registry.tasks.spawn(async move {
                let _permit = permit;
                if let Err(error) =
                    session::serve(executable, contract, setting, receive, stopped, generation)
                        .await
                {
                    errors.lock().unwrap().push(error);
                }
            });
            connections.insert(contract.schema, connection.clone());
            connection
        }
    };
    let generation = connection.generation.load(Ordering::Acquire);
    let turn = connection
        .turn
        .clone()
        .acquire_owned()
        .await
        .map_err(io::Error::other)?;
    if generation != connection.generation.load(Ordering::Acquire) {
        return Err(io::Error::other(
            "Worker session failed while this call was queued",
        ));
    }
    let (result, receive) = oneshot::channel();
    connection
        .send
        .send(Request {
            operation,
            payload,
            result,
            _turn: turn,
            _tracking: scope.resource_token(),
        })
        .await
        .map_err(|_| io::Error::other("Worker session stopped"))?;
    receive.await.map_err(io::Error::other)?
}

/// 仅供生成的私有 setting 编码器使用；配置边界已经保证它来自 UTF-8 文本。
pub fn setting_secret(value: &crate::value::secret::Secret) -> &str {
    std::str::from_utf8(&value.bytes).expect("checked text setting")
}

struct Setting {
    text: zeroize::Zeroizing<String>,
    shape: (usize, usize),
}
fn budget((values, depth): (usize, usize), header_values: usize) -> io::Result<()> {
    if values + header_values > crate::wire::MAX_VALUES || depth + 1 > crate::wire::MAX_DEPTH {
        return Err(io::Error::other("Worker frame exceeds JSON shape budget"));
    }
    Ok(())
}
