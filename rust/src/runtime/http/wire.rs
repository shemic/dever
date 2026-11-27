//! Hyper 负责语法与帧；这里仅保留 Dever 的目标、Host 和资源合同。
use super::{Header, Request, RequestHead, Response, invalid, limits::Checked};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    HeaderMap, Method, Uri,
    header::{HOST, HeaderName, HeaderValue, TE},
};
use std::io;

pub(crate) struct Origin {
    pub uri: Uri,
    pub authority: HeaderValue,
    pub host: String,
    pub port: u16,
    pub secure: bool,
}
impl Origin {
    pub fn parse(text: &str) -> io::Result<Self> {
        let uri: Uri = text.parse().map_err(invalid)?;
        let secure = match uri.scheme_str() {
            Some("http") => false,
            Some("https") => true,
            _ => return Err(invalid("origin requires http or https")),
        };
        let authority = uri
            .authority()
            .ok_or_else(|| invalid("origin requires a host"))?;
        if authority.host().is_empty()
            || authority.as_str().contains('@')
            || text.contains('#')
            || uri
                .path_and_query()
                .is_some_and(|path| path.as_str() != "/")
        {
            return Err(invalid(
                "origin cannot contain credentials, path, query or fragment",
            ));
        }
        let port = port(authority, secure)?;
        Ok(Self {
            authority: HeaderValue::from_str(authority.as_str()).map_err(invalid)?,
            host: authority.host().trim_matches(['[', ']']).into(),
            port,
            secure,
            uri,
        })
    }
}

/// 省略端口和非法端口不能混淆；客户端与 Cookie Origin 使用同一协议边界。
pub(crate) fn port(authority: &hyper::http::uri::Authority, secure: bool) -> io::Result<u16> {
    if authority.as_str() == authority.host() {
        Ok(if secure { 443 } else { 80 })
    } else {
        authority
            .port_u16()
            .ok_or_else(|| invalid("invalid HTTP port"))
    }
}

pub(super) fn request(
    value: Request,
    limits: &Checked,
    origin: Option<&Origin>,
) -> io::Result<hyper::Request<Full<Bytes>>> {
    if value.body.len() > limits.body {
        return Err(invalid("HTTP body exceeds byte limit"));
    }
    request_body(
        value.method,
        value.target,
        value.headers,
        Full::new(value.body),
        limits,
        origin,
    )
}

// 完整正文和按需上传共用一次头部校验；流式总量不受完整正文收集限额约束。
pub(super) fn request_body<B>(
    method: String,
    target_text: String,
    headers: Vec<Header>,
    body: B,
    limits: &Checked,
    origin: Option<&Origin>,
) -> io::Result<hyper::Request<B>> {
    let method = Method::from_bytes(method.as_bytes()).map_err(invalid)?;
    // Uri 会丢弃 fragment，因此必须在解析前拒绝。
    if target_text.contains('#') {
        return Err(invalid("HTTP target cannot contain a fragment"));
    }
    let initial = 80 + target_text.len() + method.as_str().len();
    // 消费已拥有的字符串，Uri 复用它的存储，不再复制一份路径。
    let uri = Uri::try_from(target_text).map_err(invalid)?;
    target(&method, &uri)?;
    let mut request = hyper::Request::new(body);
    *request.method_mut() = method;
    *request.uri_mut() = uri;
    *request.headers_mut() = header_values(headers)?;
    let authority = if let Some(origin) = origin {
        let headers = request.headers_mut();
        let mut hosts = headers.get_all(HOST).iter();
        if let Some(value) = hosts.next() {
            if !value
                .as_bytes()
                .eq_ignore_ascii_case(origin.authority.as_bytes())
                || hosts.next().is_some()
            {
                return Err(invalid("HTTP Host differs from client origin"));
            }
        } else {
            // 固定来源已经验证，直接共享协议头，不经业务 Header 再解析一次。
            headers.insert(HOST, origin.authority.clone());
        }
        origin.uri.authority().unwrap().clone()
    } else {
        host(request.headers())?
    };
    budget(
        request.headers(),
        limits.headers,
        initial,
        limits.http2.is_some(),
    )?;
    if limits.http2.is_some() {
        http2_headers(request.headers(), true)?;
        *request.version_mut() = hyper::Version::HTTP_2;
    }
    if origin.is_some() || limits.http2.is_some() {
        // 直接移交已解析的路径，避免 clone 将独占 Bytes 提升为共享存储。
        let mut parts = std::mem::take(request.uri_mut()).into_parts();
        parts.scheme = Some(origin.map_or(hyper::http::uri::Scheme::HTTP, |origin| {
            origin.uri.scheme().unwrap().clone()
        }));
        parts.authority = Some(authority);
        *request.uri_mut() = Uri::from_parts(parts).map_err(invalid)?;
    }
    Ok(request)
}

fn header_values(values: Vec<Header>) -> io::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for header in values {
        let name = HeaderName::from_bytes(header.name.as_bytes()).map_err(invalid)?;
        if matches!(
            name.as_str(),
            "content-length" | "transfer-encoding" | "upgrade"
        ) {
            return Err(invalid(
                "HTTP framing headers belong to the protocol engine",
            ));
        }
        let value = HeaderValue::from_maybe_shared(header.value).map_err(invalid)?;
        headers.append(name, value);
    }
    Ok(headers)
}

fn host(headers: &HeaderMap) -> io::Result<hyper::http::uri::Authority> {
    let mut hosts = headers.get_all(HOST).iter();
    let host = hosts
        .next()
        .ok_or_else(|| invalid("HTTP request requires Host"))?;
    let authority: hyper::http::uri::Authority =
        host.to_str().map_err(invalid)?.parse().map_err(invalid)?;
    if hosts.next().is_some() || authority.as_str().contains('@') || authority.host().is_empty() {
        return Err(invalid("invalid HTTP Host"));
    }
    Ok(authority)
}

fn target(method: &Method, uri: &Uri) -> io::Result<()> {
    if method == Method::CONNECT
        || uri.scheme().is_some()
        || uri.authority().is_some()
        || !(uri.path().starts_with('/') || (method == Method::OPTIONS && uri.path() == "*"))
    {
        return Err(invalid(
            "HTTP target must be an origin-form path or OPTIONS *",
        ));
    }
    Ok(())
}

pub(super) fn incoming(
    mut parts: hyper::http::request::Parts,
    limits: &Checked,
) -> io::Result<RequestHead> {
    let _authority = if limits.http2.is_some() {
        // h2 解码时已拒绝连接专用头和非法 TE，不再扫描同一份头。
        let uri = parts.uri.into_parts();
        let authority = uri
            .authority
            .ok_or_else(|| invalid("HTTP/2 requires authority"))?;
        if authority.host().is_empty() || authority.as_str().contains('@') {
            return Err(invalid("invalid HTTP Host"));
        }
        let mut hosts = parts.headers.get_all(HOST).iter();
        if let Some(value) = hosts.next() {
            if !value
                .as_bytes()
                .eq_ignore_ascii_case(authority.as_str().as_bytes())
                || hosts.next().is_some()
            {
                return Err(invalid("HTTP/2 Host differs from authority"));
            }
        } else {
            parts.headers.insert(
                HOST,
                HeaderValue::from_str(authority.as_str()).map_err(invalid)?,
            );
        }
        // 已解析的路径直接转移为 origin-form URI，不再解析、复制或克隆。
        parts.uri = Uri::from(
            uri.path_and_query
                .ok_or_else(|| invalid("HTTP/2 requires path"))?,
        );
        authority
    } else {
        host(&parts.headers)?
    };
    target(&parts.method, &parts.uri)?;
    let target_bytes =
        parts.uri.path().len() + parts.uri.query().map_or(0, |query| query.len() + 1);
    budget(
        &parts.headers,
        limits.headers,
        parts.method.as_str().len() + target_bytes + 16,
        limits.http2.is_some(),
    )?;
    Ok(RequestHead {
        method: parts.method,
        target: parts
            .uri
            .into_parts()
            .path_and_query
            .expect("checked origin-form"),
        headers: parts.headers,
        #[cfg(feature = "auth")]
        authority: _authority,
    })
}

pub(super) fn received(headers: &HeaderMap) -> Vec<Header> {
    headers
        .iter()
        .map(|(name, value)| Header {
            name: name.as_str().into(),
            value: Bytes::copy_from_slice(value.as_bytes()),
        })
        .collect()
}

pub(super) fn response_head(
    parts: &hyper::http::response::Parts,
    limits: &Checked,
) -> io::Result<()> {
    response_headers(&parts.headers, limits, 32)?;
    if !(200..=599).contains(&parts.status.as_u16()) {
        return Err(invalid("invalid HTTP response status"));
    }
    Ok(())
}

pub(super) async fn body(body: hyper::body::Incoming, limits: &Checked) -> io::Result<Bytes> {
    let collected = Limited::new(body, limits.body)
        .collect()
        .await
        .map_err(io::Error::other)?;
    if let Some(trailers) = collected.trailers() {
        response_headers(trailers, limits, 0)?;
    }
    Ok(collected.to_bytes())
}

pub(super) fn response(
    value: Response,
    limits: &Checked,
) -> io::Result<hyper::Response<Full<Bytes>>> {
    if !(200..=599).contains(&value.status)
        || (matches!(value.status, 204 | 205 | 304) && !value.body.is_empty())
    {
        return Err(invalid("invalid HTTP response status or body"));
    }
    if value.body.len() > limits.body {
        return Err(invalid("HTTP body exceeds byte limit"));
    }
    let headers = header_values(value.headers)?;
    budget(&headers, limits.headers, 80, limits.http2.is_some())?;
    if limits.http2.is_some() {
        http2_headers(&headers, false)?;
    }
    let mut response = hyper::Response::new(Full::new(value.body));
    *response.status_mut() = hyper::StatusCode::from_u16(value.status as u16).unwrap();
    *response.headers_mut() = headers;
    Ok(response)
}

pub(super) fn budget(
    headers: &HeaderMap,
    limit: usize,
    initial: usize,
    http2: bool,
) -> io::Result<()> {
    let bytes = headers.iter().fold(initial, |size, (name, value)| {
        size.saturating_add(name.as_str().len())
            .saturating_add(value.as_bytes().len())
            .saturating_add(if http2 { 32 } else { 4 })
    });
    if bytes > limit {
        Err(invalid("HTTP headers exceed byte limit"))
    } else {
        Ok(())
    }
}

pub(super) fn response_headers(
    headers: &HeaderMap,
    limits: &Checked,
    initial: usize,
) -> io::Result<()> {
    // h2 已验证连接专用头；响应和尾部额外禁止 TE，包括合法的 trailers 值。
    if limits.http2.is_some() && headers.contains_key(TE) {
        return Err(invalid("invalid HTTP/2 connection header"));
    }
    budget(headers, limits.headers, initial, limits.http2.is_some())
}

pub(super) fn http2_headers(headers: &HeaderMap, request: bool) -> io::Result<()> {
    for (name, value) in headers {
        if matches!(
            name.as_str(),
            "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "upgrade"
        ) || (name == TE && (!request || !value.as_bytes().eq_ignore_ascii_case(b"trailers")))
        {
            return Err(invalid("invalid HTTP/2 connection header"));
        }
    }
    Ok(())
}
