//! 元数据只随真实 HTTP 入口建立；读取不信任转发头，响应修改在成功提交后交付。
use crate::http::{Header, IncomingRequest, RequestHead};
#[derive(Debug)]
pub enum RequestError {
    Invalid,
    Forbidden,
}
use RequestError as Error;
use hyper::header::{HeaderName, HeaderValue};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
};

pub struct RequestContext {
    site: String,
    pub(super) head: RequestHead,
    pub(super) cookie: Option<Arc<crate::auth::request::Cookie>>,
    pub(super) origin: Option<Arc<crate::auth::request::Origin>>,
    peer: SocketAddr,
    id: OnceLock<String>,
    pending: Mutex<(usize, Vec<Header>)>,
    budget: usize,
}
impl RequestContext {
    pub fn new(
        request: IncomingRequest,
        peer: SocketAddr,
        budget: usize,
        route: &super::config::Route,
    ) -> Self {
        Self {
            site: route.site.clone(),
            cookie: route.cookie.clone(),
            origin: route.origin.clone(),
            head: request.head,
            peer,
            id: OnceLock::new(),
            pending: Mutex::new((0, Vec::new())),
            budget,
        }
    }
    pub fn site(&self) -> &str {
        &self.site
    }
    pub fn request_id(&self) -> &str {
        self.id.get_or_init(|| {
            // 不同容器可以有相同 PID；请求 ID 不能依赖进程号。
            let mut bytes = [0; 16];
            getrandom::getrandom(&mut bytes).expect("request ID randomness unavailable");
            uuid::Builder::from_random_bytes(bytes)
                .into_uuid()
                .to_string()
        })
    }
    pub fn method(&self) -> &str {
        self.head.method.as_str()
    }
    pub fn path(&self) -> &str {
        self.head.target.path()
    }
    pub fn client_address(&self) -> String {
        self.peer.ip().to_string()
    }
    pub fn header(&self, name: &str) -> Result<Option<String>, Error> {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Invalid)?;
        if matches!(
            name.as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key"
        ) {
            return Err(Error::Forbidden);
        }
        self.head
            .headers
            .get(name)
            .map(|value| {
                std::str::from_utf8(value.as_bytes())
                    .map(str::to_owned)
                    .map_err(|_| Error::Invalid)
            })
            .transpose()
    }
    pub fn set_header(&self, name: &str, value: &str) -> Result<(), Error> {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Invalid)?;
        if matches!(
            name.as_str(),
            "set-cookie"
                | "content-type"
                | "content-length"
                | "connection"
                | "transfer-encoding"
                | "upgrade"
                | "trailer"
                | "keep-alive"
                | "host"
                | "te"
        ) {
            return Err(Error::Forbidden);
        }
        let value = HeaderValue::from_str(value).map_err(|_| Error::Invalid)?;
        self.push_header(name.as_str(), value)
    }
    pub(super) fn push_header(&self, name: &str, value: HeaderValue) -> Result<(), Error> {
        let size = name.len() + value.as_bytes().len() + 4;
        let mut pending = self.pending.lock().unwrap();
        if size > self.budget - pending.0 {
            return Err(Error::Invalid);
        }
        pending.0 += size;
        pending.1.push(Header {
            name: name.to_owned(),
            value: crate::Bytes::copy_from_slice(value.as_bytes()),
        });
        Ok(())
    }
    pub fn take_headers(&self) -> Vec<Header> {
        std::mem::take(&mut self.pending.lock().unwrap().1)
    }
}
