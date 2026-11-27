//! Cookie 解析与编码交给库；这里只建立站点、安全类型和延迟响应的语言边界。
use super::{RequestContext, RequestError as Error};
use crate::value::secret::Secret;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cookie::Cookie;
pub use cookie::SameSite;
use hyper::header::{HeaderName, HeaderValue};

pub struct CookieOptions<'a> {
    pub path: &'a str,
    pub domain: Option<&'a str>,
    pub same_site: SameSite,
    pub secure: bool,
    pub http_only: bool,
    pub max_age: Option<i64>,
}
impl RequestContext {
    fn cookie_name(&self, name: &str) -> Result<(), Error> {
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Invalid)?;
        if self
            .cookie
            .as_ref()
            .is_some_and(|cookie| cookie.name() == name)
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
    fn read_cookie(&self, name: &str) -> Result<Option<Cookie<'_>>, Error> {
        self.cookie_name(name)?;
        crate::auth::request::find_cookie(&self.head.headers, name).map_err(|_| Error::Invalid)
    }
    pub fn cookie(&self, name: &str) -> Result<Option<String>, Error> {
        self.read_cookie(name)?
            .map(|cookie| {
                if cookie.value().starts_with("v1.") {
                    return Err(Error::Forbidden);
                }
                Ok(cookie.value().to_owned())
            })
            .transpose()
    }
    pub fn secret_cookie(&self, name: &str) -> Result<Option<Secret>, Error> {
        self.read_cookie(name)?
            .map(|cookie| {
                let value = cookie.value().strip_prefix("v1.").ok_or(Error::Invalid)?;
                URL_SAFE_NO_PAD
                    .decode(value)
                    .map(Secret::from_input)
                    .map_err(|_| Error::Invalid)
            })
            .transpose()
    }
    pub fn set_cookie(
        &self,
        name: &str,
        value: &str,
        options: CookieOptions<'_>,
    ) -> Result<(), Error> {
        if value.starts_with("v1.") {
            return Err(Error::Forbidden);
        }
        self.write_cookie(name, value, options)
    }
    pub fn set_secret_cookie(
        &self,
        name: &str,
        value: &Secret,
        options: CookieOptions<'_>,
    ) -> Result<(), Error> {
        if !options.secure || !options.http_only {
            return Err(Error::Forbidden);
        }
        self.write_cookie(
            name,
            &format!("v1.{}", URL_SAFE_NO_PAD.encode(&value.bytes)),
            options,
        )
    }
    fn write_cookie(
        &self,
        name: &str,
        value: &str,
        options: CookieOptions<'_>,
    ) -> Result<(), Error> {
        self.cookie_name(name)?;
        self.origin
            .as_ref()
            .ok_or(Error::Forbidden)?
            .check(&self.head)
            .map_err(|_| Error::Forbidden)?;
        if (options.same_site == SameSite::None
            || name.starts_with("__Secure-")
            || name.starts_with("__Host-"))
            && !options.secure
        {
            return Err(Error::Forbidden);
        }
        if name.starts_with("__Host-") && (options.path != "/" || options.domain.is_some()) {
            return Err(Error::Forbidden);
        }
        if !options.path.starts_with('/')
            || options
                .path
                .bytes()
                .any(|b| !(0x20..0x7f).contains(&b) || b == b';')
            || options.max_age.is_some_and(|age| age < 0)
        {
            return Err(Error::Invalid);
        }
        let mut cookie = Cookie::build((name, value))
            .path(options.path)
            .same_site(options.same_site)
            .secure(options.secure)
            .http_only(options.http_only);
        if let Some(domain) = options.domain {
            let host = domain.strip_prefix('.').unwrap_or(domain);
            let authority = host
                .parse::<hyper::http::uri::Authority>()
                .map_err(|_| Error::Invalid)?;
            if host.is_empty()
                || authority.host() != host
                || authority.port().is_some()
                || host.contains('@')
            {
                return Err(Error::Invalid);
            }
            cookie = cookie.domain(domain);
        }
        if let Some(age) = options.max_age {
            cookie = cookie.max_age(cookie::time::Duration::seconds(age));
        }
        let value = HeaderValue::from_str(&cookie.build().encoded().to_string())
            .map_err(|_| Error::Invalid)?;
        self.push_header("set-cookie", value)
    }
}
