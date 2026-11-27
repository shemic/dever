//! 独立 Tokio TCP 对照：共享关闭、同向串行、期限和部分写入取消。
//! 不链接 Dever；原有裸 Tokio 对端继续作为另一项保留。
use bytes::{BufMut, Bytes};
use futures_util::future::poll_fn;
use std::{
    future::Future,
    io,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    task::Poll,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Socket(Arc<State>);
struct State {
    stream: RwLock<Option<TcpStream>>,
    reader: Semaphore,
    writer: Semaphore,
    closed: CancellationToken,
    timeout: AtomicU64,
}
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "socket is closed")
}
impl Socket {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        Ok(Self(Arc::new(State {
            stream: RwLock::new(Some(stream)),
            reader: Semaphore::new(1),
            writer: Semaphore::new(1),
            closed: CancellationToken::new(),
            timeout: AtomicU64::new(0),
        })))
    }
    fn close(&self) -> io::Result<()> {
        drop(self.0.stream.write().unwrap().take().ok_or_else(closed)?);
        self.0.reader.close();
        self.0.writer.close();
        self.0.closed.cancel();
        Ok(())
    }
    fn timeout(&self, millis: u64) -> io::Result<()> {
        if millis == 0
            || tokio::time::Instant::now()
                .checked_add(Duration::from_millis(millis))
                .is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid socket timeout",
            ));
        }
        if self.0.closed.is_cancelled() {
            return Err(closed());
        }
        self.0.timeout.store(millis, Ordering::Relaxed);
        Ok(())
    }
    async fn operation<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        let work = async {
            match self.0.timeout.load(Ordering::Relaxed) {
                0 => work.await,
                millis => tokio::time::timeout(Duration::from_millis(millis), work)
                    .await
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::TimedOut, "socket operation timed out")
                    })?,
            }
        };
        tokio::select! {
            biased;
            () = self.0.closed.cancelled() => Err(closed()),
            result = work => result,
        }
    }
    async fn read(&self, limit: usize) -> io::Result<Option<Bytes>> {
        if limit == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid read size",
            ));
        }
        self.operation(async {
            let _permit = self.0.reader.acquire().await.map_err(|_| closed())?;
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(limit).map_err(io::Error::other)?;
            let count = poll_fn(|cx| {
                let state = self.0.stream.read().unwrap();
                let stream = state.as_ref().ok_or_else(closed)?;
                loop {
                    std::task::ready!(stream.poll_read_ready(cx))?;
                    match stream.try_read_buf(&mut (&mut bytes).limit(limit)) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        result => return Poll::Ready(result),
                    }
                }
            })
            .await?;
            Ok((count != 0).then(|| Bytes::from(bytes)))
        })
        .await
    }
    async fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.operation(async {
            let _permit = self.0.writer.acquire().await.map_err(|_| closed())?;
            let mut progress = PartialWrite {
                socket: self,
                partial: false,
            };
            let mut offset = 0;
            poll_fn(|cx| {
                let state = self.0.stream.read().unwrap();
                let stream = state.as_ref().ok_or_else(closed)?;
                while offset < bytes.len() {
                    std::task::ready!(stream.poll_write_ready(cx))?;
                    match stream.try_write(&bytes[offset..]) {
                        Ok(0) => {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::WriteZero,
                                "socket write returned zero",
                            )));
                        }
                        Ok(count) => {
                            offset += count;
                            progress.partial = offset < bytes.len();
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => return Poll::Ready(Err(error)),
                    }
                }
                Poll::Ready(Ok(()))
            })
            .await
        })
        .await
    }
}
struct PartialWrite<'a> {
    socket: &'a Socket,
    partial: bool,
}
impl Drop for PartialWrite<'_> {
    fn drop(&mut self) {
        if self.partial {
            let _ = self.socket.close();
        }
    }
}

async fn pair() -> io::Result<(Socket, Socket)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let client = tokio::time::timeout(
        Duration::from_secs(1),
        TcpStream::connect(listener.local_addr()?),
    )
    .await??;
    let server = listener.accept().await?.0;
    Ok((Socket::new(client)?, Socket::new(server)?))
}
async fn measure(n: i64, timeout: Option<u64>) -> io::Result<i64> {
    let (client, server) = pair().await?;
    if let Some(millis) = timeout {
        client.timeout(millis)?;
        server.timeout(millis)?;
    }
    let pattern = Bytes::from((0..251u8).collect::<Vec<_>>());
    let mut count = 0i64;
    for value in 0..n {
        let index = (value % 251) as usize;
        let piece = pattern.slice(index..index + 1);
        client.write(&piece).await?;
        let received = server.read(1).await?.expect("unexpected EOF");
        assert_eq!(received.as_ref(), &[index as u8]);
        count = count.checked_add(1).expect("count overflow");
    }
    client.close()?;
    server.close()?;
    Ok(count)
}
fn main() {
    let n = std::env::args().nth(1).unwrap().parse().unwrap();
    let timeout = std::env::args().nth(2).map(|value| value.parse().unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    println!("{}", runtime.block_on(measure(n, timeout)).unwrap());
}

#[cfg(test)]
#[path = "net_resource_tests.rs"]
mod tests;
