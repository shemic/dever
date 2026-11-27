//! 仅需要签发的入口建立上下文；Cookie 暂存到业务与事务成功后才交付响应。
use super::Config;
use crate::{
    auth::{Claims, Error, Provider, request::Cookie},
    http::{Header, IncomingRequest},
    value::{calendar::DateTime, secret::Secret},
};
use std::sync::{Arc, Mutex};

pub struct Session {
    provider: Arc<Provider>,
    cookie: Option<Arc<Cookie>>,
    site: String,
    headers: Mutex<Vec<Header>>,
}
impl Session {
    pub fn new(
        config: &Config,
        index: usize,
        request: &IncomingRequest,
        public_cookie: bool,
    ) -> Result<Self, Error> {
        let route = &config.routes[index];
        let provider = &config.providers[config.sites[&route.site]
            .auth
            .as_ref()
            .expect("bound session Provider")];
        // 匿名登录没有认证 Cookie 的 Origin 检查；在本入口补齐一次。
        if public_cookie {
            route
                .cookie
                .as_ref()
                .expect("bound session Cookie")
                .check_origin(request)?;
        }
        Ok(Self {
            provider: provider.provider.clone(),
            cookie: route.cookie.clone(),
            site: route.site.clone(),
            headers: Mutex::new(Vec::new()),
        })
    }
    fn claims(&self, subject: String, session: String, tenant: Option<String>) -> Claims {
        Claims {
            subject,
            session,
            tenant,
            site: self.site.clone(),
        }
    }
    pub fn issue(
        &self,
        subject: String,
        session: String,
        tenant: Option<String>,
    ) -> Result<Secret, Error> {
        self.provider
            .issue(&self.claims(subject, session, tenant), now()?)
    }
    pub fn issue_cookie(
        &self,
        subject: String,
        session: String,
        tenant: Option<String>,
    ) -> Result<(), Error> {
        let header = self.cookie.as_ref().expect("bound session Cookie").issue(
            &self.provider,
            &self.claims(subject, session, tenant),
            now()?,
        )?;
        self.headers.lock().unwrap().push(header);
        Ok(())
    }
    pub fn clear_cookie(&self) {
        self.headers
            .lock()
            .unwrap()
            .push(self.cookie.as_ref().expect("bound session Cookie").clear());
    }
    pub fn take_headers(&self) -> Vec<Header> {
        std::mem::take(&mut *self.headers.lock().unwrap())
    }
}
fn now() -> Result<i64, Error> {
    DateTime::now()
        .map(|value| value.millis() / 1000)
        .map_err(|cause| {
            crate::database::Error::new(crate::database::Kind::InvalidData, cause).into()
        })
}
