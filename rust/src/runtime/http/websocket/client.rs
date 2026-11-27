//! 直接使用库的握手预算和验证；DNS 复用现有有界 worker，TLS 复用配置。
use super::*;
use crate::{net, task::Scope, tls::ClientTls};
use std::net::{IpAddr, SocketAddr};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub async fn connect(
    address: &str,
    port: i64,
    target: &str,
    limits: &Limits,
    scope: &Scope,
) -> io::Result<WebSocket> {
    let address = address.parse::<IpAddr>().map_err(invalid)?;
    let port = u16::try_from(port).map_err(invalid)?;
    let uri = target.parse::<hyper::Uri>().map_err(invalid)?;
    if !target.starts_with('/')
        || target.contains('#')
        || uri.scheme().is_some()
        || uri.authority().is_some()
    {
        return Err(invalid("WebSocket target requires an origin-form path"));
    }
    open(
        &format!("ws://{}{target}", SocketAddr::new(address, port)),
        &crate::tls::system(),
        limits,
        scope,
    )
    .await
}

pub async fn open(
    url: &str,
    tls: &ClientTls,
    limits: &Limits,
    scope: &Scope,
) -> io::Result<WebSocket> {
    let limits = limits.check()?;
    if url.len() > 65536 || url.contains('#') {
        return Err(invalid("invalid WebSocket URL"));
    }
    let request = url.into_client_request().map_err(invalid)?;
    let uri = request.uri();
    let secure = match uri.scheme_str() {
        Some("ws") => false,
        Some("wss") => true,
        _ => return Err(invalid("WebSocket URL requires ws or wss")),
    };
    let authority = uri
        .authority()
        .ok_or_else(|| invalid("WebSocket URL requires a host"))?;
    if authority.as_str().contains('@') {
        return Err(invalid("WebSocket URL cannot contain credentials"));
    }
    let port = if authority.as_str() == authority.host() {
        if secure { 443 } else { 80 }
    } else {
        authority
            .port_u16()
            .ok_or_else(|| invalid("invalid WebSocket port"))?
    };
    let host = authority.host().trim_matches(['[', ']']).to_owned();
    tokio::time::timeout(limits.write, async {
        let addresses = net::addresses(&host, port.into(), scope).await?;
        let stream = TcpStream::connect(addresses.as_slice()).await?;
        stream.set_nodelay(true)?;
        let transport = if secure {
            Either::Right(Box::new(tls.connect(&host, stream, false).await?))
        } else {
            Either::Left(stream)
        };
        let (wire, response) = tokio_tungstenite::client_async_with_config(
            request,
            Either::Left(transport),
            Some(limits.config),
        )
        .await
        .map_err(io::Error::other)?;
        // 库已验证子协议；当前 API 未协商扩展，不能接受服务端自行启用压缩。
        if response.headers().contains_key("sec-websocket-extensions") {
            return Err(invalid("unsolicited WebSocket extension"));
        }
        Ok(WebSocket::new(wire, limits))
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket handshake timed out"))?
}
