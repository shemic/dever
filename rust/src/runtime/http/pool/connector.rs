//! 协议库通过此连接器取得传输；物理许可随 socket 析构，TLS 验证固定 origin。
use super::*;
use hyper::Uri;
use hyper_util::{
    client::legacy::connect::{Connected, Connection},
    rt::TokioIo,
};
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    sync::OwnedSemaphorePermit,
};
use tokio_util::either::Either;
use tower_service::Service;

#[derive(Clone)]
pub(super) struct Connector {
    addresses: Arc<Vec<SocketAddr>>,
    tls: Option<ClientTls>,
    host: String,
    http2: bool,
    physical: Arc<Semaphore>,
    timeout: Duration,
}
impl Connector {
    pub fn new(
        origin: &Origin,
        addresses: Vec<SocketAddr>,
        tls: &ClientTls,
        limits: &Checked,
    ) -> Self {
        Self {
            addresses: Arc::new(addresses),
            tls: origin.secure.then(|| tls.clone()),
            host: origin.host.clone(),
            http2: limits.http2.is_some(),
            physical: Arc::new(Semaphore::new(limits.connections)),
            timeout: limits.timeout,
        }
    }
}
impl Service<Uri> for Connector {
    type Response = TokioIo<Socket>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, _: Uri) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
            tokio::time::timeout(this.timeout, async move {
                let permit = this.physical.acquire_owned().await.map_err(|_| closed())?;
                let stream = TcpStream::connect(this.addresses.as_slice()).await?;
                stream.set_nodelay(true)?;
                let stream = match this.tls {
                    Some(tls) => {
                        Either::Right(Box::new(tls.connect(&this.host, stream, this.http2).await?))
                    }
                    None => Either::Left(stream),
                };
                Ok(TokioIo::new(Socket {
                    stream,
                    _permit: permit,
                    http2: this.http2,
                }))
            })
            .await
            .map_err(|_| timed_out())?
        })
    }
}
pub(super) struct Socket {
    // 成熟库直接分派两种传输；仅较大的 TLS 状态装箱，明文连接不再装箱。
    stream: Either<TcpStream, Box<tokio_rustls::client::TlsStream<TcpStream>>>,
    _permit: OwnedSemaphorePermit,
    http2: bool,
}
impl Connection for Socket {
    fn connected(&self) -> Connected {
        if self.http2 {
            Connected::new().negotiated_h2()
        } else {
            Connected::new()
        }
    }
}
impl AsyncRead for Socket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}
impl AsyncWrite for Socket {
    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bytes)
    }
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
