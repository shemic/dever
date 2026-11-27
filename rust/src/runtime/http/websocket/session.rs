//! 共享句柄只串行同向操作；协议短锁不跨 await，取消部分写入立即释放连接。
use super::*;
use futures_util::{Sink, Stream, stream};
use std::{
    fmt,
    future::{Future, poll_fn},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
};
use tokio::sync::Mutex as Direction;
use tokio_tungstenite::tungstenite::{
    self, Message as Frame,
    protocol::{CloseFrame, frame::coding::CloseCode},
};
use tokio_util::sync::CancellationToken;

struct State {
    wire: Mutex<Option<Wire>>,
    reader: Direction<()>,
    writer: Direction<()>,
    closing: CancellationToken,
    ended: AtomicBool,
    limits: Checked,
}
#[derive(Clone)]
pub struct WebSocket(Arc<State>);
impl fmt::Debug for WebSocket {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("WebSocket")
    }
}
impl State {
    fn abort(&self) {
        self.closing.cancel();
        self.wire.lock().unwrap().take();
    }
    fn poll<T>(
        &self,
        cx: &mut Context<'_>,
        operation: impl FnOnce(Pin<&mut Wire>, &mut Context<'_>) -> Poll<Result<T, tungstenite::Error>>,
    ) -> Poll<io::Result<T>> {
        let mut wire = self.wire.lock().unwrap();
        let wire = wire
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "WebSocket is closed"))?;
        operation(Pin::new(wire), cx).map_err(io::Error::other)
    }
}
struct Interrupted<'a>(Option<&'a State>);
impl Drop for Interrupted<'_> {
    fn drop(&mut self) {
        if let Some(state) = self.0 {
            state.abort();
        }
    }
}
impl WebSocket {
    pub(crate) fn abort(&self) {
        self.0.abort();
    }
    pub(super) fn new(wire: Wire, limits: Checked) -> Self {
        Self(Arc::new(State {
            wire: Mutex::new(Some(wire)),
            reader: Direction::new(()),
            writer: Direction::new(()),
            closing: CancellationToken::new(),
            ended: AtomicBool::new(false),
            limits,
        }))
    }
    async fn active<T>(
        &self,
        timeout: Duration,
        work: impl Future<Output = io::Result<T>>,
    ) -> io::Result<T> {
        tokio::select! {
            biased;
            () = self.0.closing.cancelled() => Err(io::Error::new(io::ErrorKind::NotConnected, "WebSocket is closing")),
            result = tokio::time::timeout(timeout, work) => result.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket operation timed out"))?,
        }
    }
    fn frame(&self, frame: Frame) -> impl Future<Output = io::Result<()>> {
        let mut frame = Some(frame);
        poll_fn(move |cx| {
            self.0.poll(cx, |mut wire, cx| {
                if frame.is_some() {
                    ready!(wire.as_mut().poll_ready(cx))?;
                    wire.as_mut().start_send(frame.take().unwrap())?;
                }
                wire.poll_flush(cx)
            })
        })
    }
    async fn flush(&self) -> io::Result<()> {
        poll_fn(|cx| self.0.poll(cx, |wire, cx| wire.poll_flush(cx))).await
    }
    async fn next(&self) -> io::Result<Option<Frame>> {
        poll_fn(|cx| {
            self.0
                .poll(cx, |wire, cx| wire.poll_next(cx).map(Option::transpose))
        })
        .await
    }
    pub async fn send(&self, message: Message) -> io::Result<()> {
        let frame = match message {
            Message::Text(value) if value.len() <= self.0.limits.message => {
                Frame::Text(value.into())
            }
            Message::Binary(value) if value.len() <= self.0.limits.message => Frame::Binary(value),
            Message::Ping(value) if value.len() <= 125 => Frame::Ping(value),
            Message::Pong(value) if value.len() <= 125 => Frame::Pong(value),
            _ => return Err(invalid("WebSocket message exceeds byte limit")),
        };
        self.active(self.0.limits.write, async {
            let _writer = self.0.writer.lock().await;
            let mut interrupted = Interrupted(Some(&self.0));
            self.frame(frame).await?;
            interrupted.0 = None;
            Ok(())
        })
        .await
    }
    pub async fn receive(&self) -> io::Result<Option<Message>> {
        if self.0.ended.load(Ordering::Acquire) {
            return Ok(None);
        }
        let result = self
            .active(self.0.limits.idle, async {
                let _reader = self.0.reader.lock().await;
                if self.0.ended.load(Ordering::Acquire) {
                    return Ok(None);
                }
                let message = match self.next().await? {
                    Some(Frame::Text(value)) => Some(Message::Text(value.to_string())),
                    Some(Frame::Binary(value)) => Some(Message::Binary(value)),
                    Some(Frame::Pong(value)) => Some(Message::Pong(value)),
                    Some(Frame::Ping(value)) => {
                        let _writer = self.0.writer.lock().await;
                        tokio::time::timeout(self.0.limits.write, self.flush())
                            .await
                            .map_err(|_| {
                                io::Error::new(io::ErrorKind::TimedOut, "WebSocket pong timed out")
                            })??;
                        Some(Message::Ping(value))
                    }
                    Some(Frame::Close(_)) | None => {
                        let _writer = self.0.writer.lock().await;
                        let _interrupted = Interrupted(Some(&self.0));
                        match tokio::time::timeout(self.0.limits.write, self.flush())
                            .await
                            .map_err(|_| {
                                io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "WebSocket close reply timed out",
                                )
                            })? {
                            Ok(()) => {}
                            Err(error)
                                if error.get_ref().is_some_and(|cause| {
                                    matches!(
                                        cause.downcast_ref::<tungstenite::Error>(),
                                        Some(tungstenite::Error::ConnectionClosed)
                                    )
                                }) => {}
                            Err(error) => return Err(error),
                        }
                        self.0.ended.store(true, Ordering::Release);
                        None
                    }
                    Some(Frame::Frame(_)) => unreachable!("tungstenite delivers complete messages"),
                };
                Ok(message)
            })
            .await;
        if result.is_err() && !self.0.closing.is_cancelled() {
            self.0.abort();
        }
        result
    }
    pub fn messages<T: Send + 'static>(
        &self,
        convert: fn(io::Result<Message>) -> T,
    ) -> crate::stream::AsyncStream<T> {
        crate::stream::AsyncStream::new(stream::unfold(
            Some(self.clone()),
            move |socket| async move {
                let socket = socket?;
                match socket.receive().await {
                    Ok(Some(value)) => Some((Ok(convert(Ok(value))), Some(socket))),
                    Ok(None) => None,
                    Err(error) => Some((Ok(convert(Err(error))), None)),
                }
            },
        ))
    }
    pub async fn close(&self, code: i64, reason: &str) -> io::Result<()> {
        let code = CloseCode::from(u16::try_from(code).map_err(invalid)?);
        if !code.is_allowed() || reason.len() > 123 {
            return Err(invalid("invalid WebSocket close code or reason"));
        }
        if self.0.closing.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "WebSocket is closed",
            ));
        }
        self.0.closing.cancel();
        let _interrupted = Interrupted(Some(&self.0));
        tokio::time::timeout(self.0.limits.write, async {
            let writer = self.0.writer.lock().await;
            self.frame(Frame::Close(Some(CloseFrame {
                code,
                reason: reason.to_owned().into(),
            })))
            .await?;
            drop(writer);
            let _reader = self.0.reader.lock().await;
            loop {
                match self.next().await? {
                    Some(Frame::Close(_)) | None => {
                        self.0.ended.store(true, Ordering::Release);
                        return Ok(());
                    }
                    _ => self.flush().await?,
                }
            }
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket close timed out"))?
    }
}
