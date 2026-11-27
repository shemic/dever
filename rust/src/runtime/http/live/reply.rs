//! 方向锁覆盖一次提交；单块队列提供背压，开始、写入和结束只按真实状态判断。
use super::*;
use hyper::Response as HttpResponse;
use std::{fmt, future::Future};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub(super) enum Content {
    Full(http_body_util::Full<Bytes>),
    Stream(mpsc::Receiver<Bytes>, bool),
}
pub(super) struct Head {
    pub response: HttpResponse<()>,
    pub content: Content,
}
enum Phase {
    Pending {
        sender: oneshot::Sender<Head>,
        upgrade: Option<crate::http::websocket::Upgrade>,
    },
    Streaming {
        sender: mpsc::Sender<Bytes>,
        sse: bool,
    },
    Finished,
}
struct State {
    phase: Mutex<Phase>,
    limits: Arc<Checked>,
    live: Live,
    closed: CancellationToken,
    upgraded: std::sync::OnceLock<crate::http::websocket::WebSocket>,
}
#[derive(Clone)]
pub struct HttpReply(Arc<State>);
impl fmt::Debug for HttpReply {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("HttpReply")
    }
}
impl HttpReply {
    pub(super) fn new(
        limits: Arc<Checked>,
        live: Live,
        upgrade: Option<crate::http::websocket::Upgrade>,
    ) -> (Self, oneshot::Receiver<Head>) {
        let (send, receive) = oneshot::channel();
        (
            Self(Arc::new(State {
                phase: Mutex::new(Phase::Pending {
                    sender: send,
                    upgrade,
                }),
                limits,
                live,
                closed: CancellationToken::new(),
                upgraded: std::sync::OnceLock::new(),
            })),
            receive,
        )
    }
    pub(super) fn cancelled(&self) -> impl Future<Output = ()> + '_ {
        self.0.closed.cancelled()
    }
    pub(super) fn cancel(&self) {
        self.0.closed.cancel();
        if let Some(socket) = self.0.upgraded.get() {
            socket.abort();
        }
    }
    pub(crate) fn own_websocket(
        &self,
        socket: crate::http::websocket::WebSocket,
    ) -> io::Result<()> {
        self.0
            .upgraded
            .set(socket)
            .expect("one upgrade per response");
        // 注册和路由取消可在不同任务发生；注册之后再确认，保证二者都能释放传输。
        if self.0.closed.is_cancelled() {
            self.0.upgraded.get().unwrap().abort();
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "HTTP reply is closed",
            ));
        }
        Ok(())
    }
    pub(super) fn guard(&self) -> ReplyGuard {
        ReplyGuard(self.clone())
    }
    pub(super) async fn returned(&self) -> io::Result<()> {
        if matches!(*self.0.phase.lock().await, Phase::Finished) {
            Ok(())
        } else {
            Err(invalid(
                "HTTP handler returned without finishing its response",
            ))
        }
    }
    async fn bounded<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        tokio::select! {
            biased;
            () = self.cancelled() => Err(io::Error::new(io::ErrorKind::NotConnected, "HTTP reply is closed")),
            result = tokio::time::timeout(self.0.limits.timeout, work) => result.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "HTTP reply write timed out"))?,
        }
    }
    pub async fn respond(&self, response: Response) -> io::Result<()> {
        let (parts, body) = wire::response(response, &self.0.limits)?.into_parts();
        self.begin(
            Head {
                response: HttpResponse::from_parts(parts, ()),
                content: Content::Full(body),
            },
            Phase::Finished,
        )
        .await
    }
    pub async fn start(&self, status: i64, headers: Vec<Header>) -> io::Result<()> {
        self.start_as(status, headers, false).await
    }
    pub(crate) async fn upgrade(&self) -> io::Result<hyper::upgrade::OnUpgrade> {
        self.bounded(async {
            let mut phase = self.0.phase.lock().await;
            let Phase::Pending { upgrade, .. } = &mut *phase else {
                return Err(invalid("HTTP response already started"));
            };
            let upgrade = upgrade
                .take()
                .ok_or_else(|| invalid("WebSocket upgrade already consumed"))?;
            let response = upgrade.response?;
            let Phase::Pending { sender, .. } = std::mem::replace(&mut *phase, Phase::Finished)
            else {
                unreachable!()
            };
            sender
                .send(Head {
                    response,
                    content: Content::Full(http_body_util::Full::new(Bytes::new())),
                })
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "HTTP peer closed before upgrade")
                })?;
            Ok(upgrade.pending)
        })
        .await
    }
    pub(super) async fn start_as(
        &self,
        status: i64,
        headers: Vec<Header>,
        sse: bool,
    ) -> io::Result<()> {
        if matches!(status, 204 | 205 | 304) {
            return Err(invalid("HTTP status requires a complete response"));
        }
        let response = wire::response(
            Response {
                status,
                headers,
                body: Bytes::new(),
            },
            &self.0.limits,
        )?
        .map(|_| ());
        let (sender, receiver) = mpsc::channel(1);
        self.begin(
            Head {
                response,
                content: Content::Stream(receiver, sse),
            },
            Phase::Streaming { sender, sse },
        )
        .await
    }
    async fn begin(&self, head: Head, next: Phase) -> io::Result<()> {
        self.bounded(async {
            let mut phase = self.0.phase.lock().await;
            if !matches!(*phase, Phase::Pending { .. }) {
                return Err(invalid("HTTP response already started"));
            }
            let Phase::Pending { sender, .. } = std::mem::replace(&mut *phase, next) else {
                unreachable!()
            };
            sender
                .send(head)
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "HTTP response peer closed"))
        })
        .await
    }
    pub async fn write(&self, bytes: Bytes) -> io::Result<()> {
        self.send(bytes, false).await
    }
    pub(super) async fn send(&self, bytes: Bytes, event: bool) -> io::Result<()> {
        if bytes.len() > self.0.live.chunk {
            return Err(invalid("HTTP response chunk exceeds byte limit"));
        }
        self.bounded(async {
            let phase = self.0.phase.lock().await;
            let Phase::Streaming { sender, sse } = &*phase else {
                return Err(invalid("HTTP response is not streaming"));
            };
            if event != *sse {
                return Err(invalid("SSE responses require event writes"));
            }
            sender
                .send(bytes)
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "HTTP response peer closed"))
        })
        .await
    }
    pub async fn finish(&self) -> io::Result<()> {
        self.bounded(async {
            let mut phase = self.0.phase.lock().await;
            if !matches!(*phase, Phase::Streaming { .. }) {
                return Err(invalid("HTTP response is not streaming"));
            }
            *phase = Phase::Finished;
            Ok(())
        })
        .await
    }
}

pub(super) struct ReplyGuard(HttpReply);
impl Drop for ReplyGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
