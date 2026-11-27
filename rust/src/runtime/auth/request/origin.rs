//! 复用 HTTP 已有 Origin 解析；不另写 URL 或端口解析器。
use super::Error;
use crate::http::RequestHead;
use hyper::header::ORIGIN;

pub struct Origin(crate::http::Origin);
impl Origin {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let origin = crate::http::Origin::parse(value).map_err(|_| Error::Forbidden)?;
        if origin.port == 0 {
            return Err(Error::Forbidden);
        }
        Ok(Self(origin))
    }
    pub(super) fn secure(&self) -> bool {
        self.0.secure
    }
    pub(crate) fn check(&self, head: &RequestHead) -> Result<(), Error> {
        let mut origins = head.headers.get_all(ORIGIN).iter();
        let origin = origins.next().ok_or(Error::Forbidden)?;
        if origins.next().is_some() {
            return Err(Error::Forbidden);
        }
        let origin =
            Self::parse(std::str::from_utf8(origin.as_bytes()).map_err(|_| Error::Forbidden)?)?;
        let host = &head.authority;
        let port = crate::http::port(host, self.0.secure).map_err(|_| Error::Forbidden)?;
        if self.0.secure != origin.0.secure
            || !self.0.host.eq_ignore_ascii_case(&origin.0.host)
            || self.0.port != origin.0.port
            || !self
                .0
                .host
                .eq_ignore_ascii_case(host.host().trim_matches(['[', ']']))
            || self.0.port != port
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}
