//! 两个方向独立串行；取消部分写入须关闭连接，避免下次写入接在残缺消息之后。
use super::{duration, endpoint::Endpoint, timed};
use crate::{Bytes, io::read_limit};
use bytes::BufMut;
use futures_util::{future::Either, task::AtomicWaker};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Poll, ready},
    time::Duration,
};
use tokio::{io::AsyncWrite, net::TcpStream, sync::Semaphore};

#[derive(Clone)]
pub struct Socket(Arc<State>);
struct State {
    endpoint: Endpoint<TcpStream>,
    reader: Semaphore,
    writer: Semaphore,
    read_wake: AtomicWaker,
    write_wake: AtomicWaker,
    timeout: AtomicU64,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Socket")
    }
}

impl Socket {
    pub(super) fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        Ok(Self(Arc::new(State {
            endpoint: Endpoint::new(stream),
            reader: Semaphore::new(1),
            writer: Semaphore::new(1),
            read_wake: AtomicWaker::new(),
            write_wake: AtomicWaker::new(),
            timeout: AtomicU64::new(0),
        })))
    }

    pub fn close(&self) -> io::Result<()> {
        self.0.endpoint.close()?;
        self.0.reader.close();
        self.0.writer.close();
        self.0.read_wake.wake();
        self.0.write_wake.wake();
        Ok(())
    }
    pub(super) fn check_open(&self) -> io::Result<()> {
        self.0.endpoint.with(|_| Ok(()))
    }

    pub fn timeout(&self, millis: i64) -> io::Result<()> {
        let duration = duration(millis)?;
        self.check_open()?;
        self.0
            .timeout
            .store(duration.as_millis() as u64, Ordering::Relaxed);
        Ok(())
    }

    fn operation<T>(
        &self,
        operation: impl Future<Output = io::Result<T>>,
    ) -> impl Future<Output = io::Result<T>> {
        match self.0.timeout.load(Ordering::Relaxed) {
            0 => Either::Left(operation),
            millis => Either::Right(timed(Duration::from_millis(millis), operation)),
        }
    }

    pub async fn read(&self, limit: i64) -> io::Result<Option<Bytes>> {
        self.read_chunk(read_limit(limit)?).await
    }

    pub(super) fn read_chunk(
        &self,
        limit: usize,
    ) -> impl Future<Output = io::Result<Option<Bytes>>> {
        self.operation(async move {
            let mut bytes = Vec::new();
            let count = self
                .0
                .endpoint
                .wait(&self.0.reader, &self.0.read_wake, |stream, cx| {
                    if bytes.capacity() == 0 {
                        bytes.try_reserve_exact(limit).map_err(io::Error::other)?;
                    }
                    tokio_util::io::poll_read_buf(
                        Pin::new(stream),
                        cx,
                        &mut (&mut bytes).limit(limit),
                    )
                })
                .await?;
            Ok((count != 0).then(|| Bytes::from(bytes)))
        })
    }

    pub async fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.operation(async {
            let mut progress = WriteProgress {
                socket: self,
                partial: false,
            };
            let mut offset = 0;
            self.0
                .endpoint
                .wait(&self.0.writer, &self.0.write_wake, move |stream, cx| {
                    // 整值捕获析构守卫，不能让闭包只复制 partial 字段。
                    let progress = &mut progress;
                    while offset < bytes.len() {
                        let count =
                            ready!(Pin::new(&mut *stream).poll_write(cx, &bytes[offset..]))?;
                        if count == 0 {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::WriteZero,
                                "socket write returned zero bytes",
                            )));
                        }
                        offset += count;
                        progress.partial = offset < bytes.len();
                    }
                    Poll::Ready(Ok(()))
                })
                .await
        })
        .await
    }
}

struct WriteProgress<'a> {
    socket: &'a Socket,
    partial: bool,
}
impl Drop for WriteProgress<'_> {
    fn drop(&mut self) {
        if self.partial {
            // close 唯一的普通失败是已关闭；两种结果都已撤销连接。
            let _ = self.socket.close();
        }
    }
}
