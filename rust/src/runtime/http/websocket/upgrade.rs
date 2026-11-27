//! Hyper 交付升级后的传输和预读数据，tungstenite 生成握手响应。
use super::*;
use hyper::{Response, body::Incoming, upgrade::OnUpgrade};
use hyper_util::rt::TokioIo;
use tokio_tungstenite::tungstenite::{
    handshake::server::create_response_with_body, protocol::Role,
};

pub(crate) struct Upgrade {
    pub response: io::Result<Response<()>>,
    pub pending: OnUpgrade,
}
impl Upgrade {
    pub(crate) fn new(request: &mut hyper::Request<Incoming>) -> Self {
        let response = if request.version() != hyper::Version::HTTP_11
            || request.headers().contains_key("transfer-encoding")
            || ["upgrade", "sec-websocket-key", "sec-websocket-version"]
                .iter()
                .any(|name| request.headers().get_all(*name).iter().count() != 1)
        {
            Err(invalid(
                "WebSocket requires an empty HTTP/1.1 upgrade request",
            ))
        } else {
            create_response_with_body(request, || ()).map_err(invalid)
        };
        Self {
            response,
            pending: hyper::upgrade::on(request),
        }
    }
}
pub async fn accept(reply: &crate::http::HttpReply, limits: &Limits) -> io::Result<WebSocket> {
    let limits = limits.check()?;
    let pending = reply.upgrade().await?;
    tokio::time::timeout(limits.write, async {
        let upgraded = pending.await.map_err(io::Error::other)?;
        let wire = WebSocketStream::from_raw_socket(
            Either::Right(TokioIo::new(upgraded)),
            Role::Server,
            Some(limits.config),
        )
        .await;
        let socket = WebSocket::new(wire, limits);
        reply.own_websocket(socket.clone())?;
        Ok(socket)
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket upgrade timed out"))?
}
