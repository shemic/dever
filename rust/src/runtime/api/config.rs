//! 配置在启动绑定到编译过的入口和 verify；请求不能指定 Provider 或权限命名空间。
use crate::{
    auth::{Provider, request::Cookie},
    http::{IncomingRequest, Limits},
    value::secret::Secret,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Http {
    pub host: String,
    pub port: i64,
    pub tls: Option<Tls>,
    #[serde(default = "shutdown_ms")]
    pub shutdown_ms: u64,
    #[cfg(feature = "upload")]
    pub upload: Option<Arc<crate::upload::Config>>,
    #[serde(default = "limits")]
    pub limits: Limits,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    certificate: String,
    key: String,
}
fn shutdown_ms() -> u64 {
    30_000
}
fn limits() -> Limits {
    Limits {
        header_bytes: 16384,
        body_bytes: 16 * 1024 * 1024,
        timeout_ms: 30000,
        connections: 128,
        http2: None,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub front: Option<super::web::Mount>,
    pub path: String,
    pub hosts: Vec<String>,
    pub auth: Option<String>,
    pub origin: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub verify: String,
    pub cookie: Option<String>,
    #[serde(rename = "jwtSecret")]
    pub key: Secret,
    #[serde(rename = "ttlSeconds")]
    pub ttl: i64,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    pub providers: BTreeMap<String, ProviderConfig>,
}
#[derive(Deserialize)]
pub struct Settings {
    pub http: Http,
    pub sites: BTreeMap<String, Site>,
    #[serde(default)]
    pub auth: Auth,
}
pub struct Config {
    pub(super) web: BTreeMap<String, (String, &'static super::web::Asset)>,
    directory: std::path::PathBuf,
    pub http: Http,
    pub sites: BTreeMap<String, Site>,
    pub providers: BTreeMap<String, BoundProvider>,
    pub routes: Vec<Route>,
}
pub struct BoundProvider {
    pub provider: Arc<Provider>,
    pub verify: usize,
}
pub struct Route {
    pub site: String,
    pub cookie: Option<Arc<Cookie>>,
    pub origin: Option<Arc<crate::auth::request::Origin>>,
}
impl Settings {
    pub fn bind(
        self,
        path: &std::path::Path,
        entries: &[(&str, bool)],
        verifiers: &[&str],
    ) -> Result<Config, String> {
        #[cfg(feature = "upload")]
        let mut http = self.http;
        #[cfg(not(feature = "upload"))]
        let http = self.http;
        #[cfg(feature = "upload")]
        if let Some(upload) = &mut http.upload {
            Arc::get_mut(upload)
                .expect("newly decoded upload config")
                .bind(path)?;
        }
        http.host
            .parse::<std::net::IpAddr>()
            .map_err(|e| e.to_string())?;
        if !(1..=65535).contains(&http.port) {
            return Err("invalid API listener port".into());
        }
        if !(1..=3_600_000).contains(&http.shutdown_ms) {
            return Err("http.shutdown_ms must be between 1 and 3600000".into());
        }
        let mut providers = BTreeMap::new();
        let mut cookies = BTreeMap::new();
        for (name, value) in self.auth.providers {
            let verify = verifiers
                .iter()
                .position(|&v| v == value.verify)
                .ok_or_else(|| format!("unknown compiled Provider verify: {}", value.verify))?;
            let provider =
                Provider::new(name.clone(), value.key, value.ttl).map_err(|e| e.to_string())?;
            cookies.insert(name.clone(), value.cookie);
            providers.insert(
                name,
                BoundProvider {
                    provider: Arc::new(provider),
                    verify,
                },
            );
        }
        let sites = self.sites.values().collect::<Vec<_>>();
        for (i, site) in sites.iter().enumerate() {
            if site.path.starts_with('/')
                || site.path.ends_with('/')
                || site.path.split('/').any(|p| matches!(p, "." | ".."))
                || site.hosts.is_empty()
                || site.hosts.iter().any(|h| !valid_host(h))
            {
                return Err("invalid site path or hosts".into());
            }
            if sites[i + 1..].iter().any(|other| {
                matches_path(&site.path, &other.path) || matches_path(&other.path, &site.path)
            }) {
                return Err("overlapping site paths".into());
            }
            if site
                .auth
                .as_ref()
                .is_some_and(|name| !providers.contains_key(name))
            {
                return Err("unknown site Provider".into());
            }
        }
        let mut routes = Vec::new();
        for &(topic, protected) in entries {
            let (name, site) = self
                .sites
                .iter()
                .find(|(_, s)| matches_path(topic, &s.path))
                .ok_or("every HTTP entry requires one configured site")?;
            if protected && site.auth.is_none() {
                return Err("authenticated entry requires a site Provider".into());
            }
            let cookie = site
                .auth
                .as_ref()
                .and_then(|name| cookies[name].as_ref())
                .map(|cookie| {
                    Cookie::new(
                        cookie.clone(),
                        site.origin
                            .as_deref()
                            .ok_or("Cookie requires a site origin")?,
                    )
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
                })
                .transpose()?;
            routes.push(Route {
                site: name.clone(),
                cookie,
                origin: site
                    .origin
                    .as_deref()
                    .map(crate::auth::request::Origin::parse)
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .map(Arc::new),
            });
        }
        Ok(Config {
            web: BTreeMap::new(),
            directory: path
                .parent()
                .ok_or("configuration has no directory")?
                .to_owned(),
            http,
            sites: self.sites,
            providers,
            routes,
        })
    }
}
impl Config {
    pub fn tls(&self) -> std::io::Result<Option<crate::tls::ServerTls>> {
        let Some(tls) = &self.http.tls else {
            return Ok(None);
        };
        let certificate = std::fs::read(self.directory.join(&tls.certificate))?;
        let key = zeroize::Zeroizing::new(std::fs::read(self.directory.join(&tls.key))?);
        crate::tls::server(&certificate, &key).map(Some)
    }

    pub fn accepts(&self, index: usize, request: &IncomingRequest) -> bool {
        self.accepts_site(&self.routes[index].site, request)
    }

    pub(super) fn accepts_site(&self, site: &str, request: &IncomingRequest) -> bool {
        let host = request.head.authority.host();
        self.sites[site]
            .hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
    }
}
fn matches_path(topic: &str, path: &str) -> bool {
    path.is_empty()
        || topic == path
        || topic
            .strip_prefix(path)
            .is_some_and(|tail| tail.starts_with('/'))
}
fn valid_host(host: &str) -> bool {
    host.parse::<hyper::http::uri::Authority>()
        .is_ok_and(|a| a.port().is_none() && a.host() == host && !host.contains('@'))
}
