//! HTTP 的认证输入只在入口解析；Cookie 写操作核对部署声明的 Origin，不信任代理头。
mod origin;
use super::{Claims, Error, Identity, Provider, Verified};
use crate::{
    http::{Header, IncomingRequest},
    value::secret::Secret,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::{
    HeaderMap,
    header::{AUTHORIZATION, COOKIE},
};
pub use origin::Origin;

pub struct Cookie {
    name: String,
    origin: Origin,
    secure: bool,
}
impl Cookie {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn new(name: String, origin: &str) -> Result<Self, Error> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        {
            return Err(Error::InvalidProvider);
        }
        let origin = Origin::parse(origin).map_err(|_| Error::InvalidProvider)?;
        Ok(Self {
            name,
            secure: origin.secure(),
            origin,
        })
    }
    pub fn issue(&self, provider: &Provider, claims: &Claims, now: i64) -> Result<Header, Error> {
        let token = provider.issue(claims, now)?;
        let value = URL_SAFE_NO_PAD.encode(&token.bytes);
        Ok(self.header(&format!("v1.{value}"), provider.ttl))
    }
    /// 只移除浏览器 Cookie；服务端会话撤销仍由项目完成。
    pub fn clear(&self) -> Header {
        self.header("", 0)
    }
    pub fn check_origin(&self, request: &IncomingRequest) -> Result<(), Error> {
        self.origin.check(&request.head)
    }
    fn header(&self, value: &str, age: i64) -> Header {
        let cookie = cookie::Cookie::build((self.name.as_str(), value))
            .path("/")
            .http_only(true)
            .same_site(cookie::SameSite::Lax)
            .max_age(cookie::time::Duration::seconds(age))
            .secure(self.secure)
            .build();
        Header {
            name: "set-cookie".into(),
            value: cookie.to_string().into(),
        }
    }
}

pub async fn authenticate(
    provider: &Provider,
    cookie: Option<&Cookie>,
    request: &IncomingRequest,
    site: &str,
    public: bool,
    now: i64,
    verify: impl AsyncFnOnce(&Claims) -> Result<Identity, Error>,
) -> Result<Option<Verified>, Error> {
    let token = token(request, cookie.map(|cookie| cookie.name.as_str()), public)?;
    let Some((token, from_cookie)) = token else {
        return if public {
            Ok(None)
        } else {
            Err(Error::Unauthorized)
        };
    };
    if from_cookie && !matches!(request.method(), "GET" | "HEAD" | "OPTIONS") {
        cookie.unwrap().check_origin(request)?;
    }
    super::authenticate(provider, &token, site, now, verify)
        .await
        .map(Some)
}

fn token(
    request: &IncomingRequest,
    cookie: Option<&str>,
    public: bool,
) -> Result<Option<(Secret, bool)>, Error> {
    let mut authorization = request.head.headers.get_all(AUTHORIZATION).iter();
    let bearer = authorization.next();
    if authorization.next().is_some() {
        return Err(Error::Unauthorized);
    }
    let cookie = if public {
        None
    } else {
        cookie
            .map(|name| find_cookie(&request.head.headers, name))
            .transpose()?
            .flatten()
    };
    if bearer.is_some() && cookie.is_some() {
        return Err(Error::Unauthorized);
    }
    if let Some(header) = bearer {
        let value = std::str::from_utf8(header.as_bytes()).map_err(|_| Error::Unauthorized)?;
        let (scheme, value) = value.split_once(' ').ok_or(Error::Unauthorized)?;
        if !scheme.eq_ignore_ascii_case("bearer")
            || value.is_empty()
            || value.bytes().any(|byte| byte.is_ascii_whitespace())
        {
            return Err(Error::Unauthorized);
        }
        return Ok(Some((Secret::from_input(value.as_bytes().to_vec()), false)));
    }
    cookie
        .map(|value| {
            let value = value
                .value()
                .strip_prefix("v1.")
                .ok_or(Error::Unauthorized)?;
            let bytes = URL_SAFE_NO_PAD
                .decode(value)
                .map_err(|_| Error::Unauthorized)?;
            Ok((Secret::from_input(bytes), true))
        })
        .transpose()
}
pub(crate) fn find_cookie<'a>(
    headers: &'a HeaderMap,
    name: &str,
) -> Result<Option<cookie::Cookie<'a>>, Error> {
    let mut found = None;
    for header in headers.get_all(COOKIE).iter() {
        let value = std::str::from_utf8(header.as_bytes()).map_err(|_| Error::Unauthorized)?;
        for cookie in cookie::Cookie::split_parse_encoded(value) {
            let cookie = cookie.map_err(|_| Error::Unauthorized)?;
            if cookie.name() == name && found.replace(cookie).is_some() {
                return Err(Error::Unauthorized);
            }
        }
    }
    Ok(found)
}
