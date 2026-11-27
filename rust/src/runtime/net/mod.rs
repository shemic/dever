//! TCP 使用 Tokio 驱动；DNS 交给既有有界 worker，不另建线程池或重试层。
mod endpoint;
mod socket;
mod stream;
use crate::task::Scope;
use endpoint::Endpoint;
use futures_util::task::AtomicWaker;
pub use socket::Socket;
use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore},
};

#[derive(Clone)]
pub struct Listener(Arc<AcceptState>);
struct AcceptState {
    endpoint: Endpoint<TcpListener>,
    accepting: Semaphore,
    wake: AtomicWaker,
    closed: OnceLock<Notify>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Listener")
    }
}

pub async fn connect(host: &str, port: i64, scope: &Scope) -> io::Result<Socket> {
    let addresses = addresses(host, port, scope).await?;
    Socket::new(TcpStream::connect(addresses.as_slice()).await?)
}

pub async fn connect_timeout(address: &str, port: i64, millis: i64) -> io::Result<Socket> {
    let address = address
        .parse::<IpAddr>()
        .map_err(|_| invalid("timed connect requires a numeric IP address"))?;
    let address = SocketAddr::new(address, port_number(port)?);
    timed(duration(millis)?, async {
        Socket::new(TcpStream::connect(address).await?)
    })
    .await
}

pub async fn listen(host: &str, port: i64, scope: &Scope) -> io::Result<Listener> {
    let addresses = addresses(host, port, scope).await?;
    Ok(Listener(Arc::new(AcceptState {
        endpoint: Endpoint::new(TcpListener::bind(addresses.as_slice()).await?),
        accepting: Semaphore::new(1),
        wake: AtomicWaker::new(),
        closed: OnceLock::new(),
    })))
}

pub(crate) async fn addresses(host: &str, port: i64, scope: &Scope) -> io::Result<Vec<SocketAddr>> {
    let port = port_number(port)?;
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(address, port)]);
    }
    let host = host.to_owned();
    scope
        .parallel(move || {
            (host.as_str(), port)
                .to_socket_addrs()
                .map(Iterator::collect)
        })
        .await
        .map_err(|error| io::Error::other(format!("DNS worker: {error:?}")))?
}

impl Listener {
    pub fn close(&self) -> io::Result<()> {
        self.0.endpoint.close()?;
        self.0.accepting.close();
        self.0.wake.wake();
        if let Some(closed) = self.0.closed.get() {
            closed.notify_waiters();
        }
        Ok(())
    }

    pub fn port(&self) -> io::Result<i64> {
        self.0
            .endpoint
            .with(|listener| Ok(i64::from(listener.local_addr()?.port())))
    }

    pub async fn accept(&self) -> io::Result<Socket> {
        let (stream, _) = self.accept_tcp().await?;
        Socket::new(stream)
    }

    pub(crate) async fn accept_tcp(&self) -> io::Result<(TcpStream, SocketAddr)> {
        self.0
            .endpoint
            .wait(&self.0.accepting, &self.0.wake, |listener, cx| {
                listener.poll_accept(cx)
            })
            .await
    }

    #[cfg(feature = "http")]
    pub(crate) fn is_closed(&self) -> bool {
        self.0.accepting.is_closed()
    }

    #[cfg(feature = "http")]
    pub(crate) async fn closed(&self) {
        let notified = self.0.closed.get_or_init(Notify::new).notified();
        // 先建立通知，再读关闭状态，避免关闭恰好发生在登记之间。
        if !self.is_closed() {
            notified.await;
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn port_number(port: i64) -> io::Result<u16> {
    u16::try_from(port).map_err(|_| invalid("port must be between 0 and 65535"))
}
fn duration(millis: i64) -> io::Result<Duration> {
    let millis = u64::try_from(millis)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("timeout must be a positive Int"))?;
    let duration = Duration::from_millis(millis);
    std::time::Instant::now()
        .checked_add(duration)
        .ok_or_else(|| invalid("network deadline is out of range"))?;
    Ok(duration)
}
async fn timed<T>(
    duration: Duration,
    operation: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout(duration, operation)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "network operation timed out"))?
}
