//! 只查编译时内嵌的公开文件；URL 永远不会成为运行时文件系统路径。
use super::{Config, Error};
use crate::{
    Bytes,
    http::{Header, IncomingRequest, Response},
};
use serde::Deserialize;

pub struct Asset {
    pub component: &'static str,
    pub name: &'static str,
    pub content_type: &'static str,
    pub bytes: &'static [u8],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub component: String,
    pub path: String,
}

impl Config {
    pub fn bind_web(
        &mut self,
        assets: &'static [Asset],
        api: &[(&str, bool)],
    ) -> Result<(), String> {
        for (site, settings) in &self.sites {
            let Some(mount) = &settings.front else {
                continue;
            };
            if !mount.path.starts_with('/')
                || !mount.path.ends_with('/')
                || mount.path.contains(['?', '#', '%', '\\'])
                || mount.path.split('/').any(|p| matches!(p, "." | ".."))
            {
                return Err("front path must be an absolute URL directory ending in /".into());
            }
            let selected = assets
                .iter()
                .filter(|asset| asset.component == mount.component)
                .collect::<Vec<_>>();
            if selected.is_empty() {
                return Err(format!(
                    "front component {} has no embedded files",
                    mount.component
                ));
            }
            for asset in selected {
                let path = format!("{}{}", mount.path, asset.name);
                let mut paths = vec![path];
                if asset.name == "index.html" || asset.name.ends_with("/index.html") {
                    paths.push(format!(
                        "{}{}",
                        mount.path,
                        asset.name.strip_suffix("index.html").unwrap()
                    ));
                }
                for path in paths {
                    if api.iter().any(|(route, detail)| {
                        path == *route
                            || *detail
                                && path
                                    .strip_prefix(route)
                                    .is_some_and(|rest| rest.starts_with('/'))
                    }) {
                        return Err(format!("web resource conflicts with API route: {path}"));
                    }
                    if self
                        .web
                        .insert(path.clone(), (site.clone(), asset))
                        .is_some()
                    {
                        return Err(format!("web routes overlap: {path}"));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn web_response(&self, request: &IncomingRequest) -> Result<Response, Error> {
        let path = request.path();
        let path = percent_encoding::percent_decode_str(path)
            .decode_utf8()
            .map_err(|_| Error::invalid("web path must be UTF-8"))?;
        let (site, asset) = self
            .web
            .get(path.as_ref())
            .ok_or_else(|| Error::new(404, "unknown web resource"))?;
        if !self.accepts_site(site, request) {
            return Err(Error::new(404, "unknown site host"));
        }
        if !matches!(request.method(), "GET" | "HEAD") {
            return Ok(super::method_not_allowed("GET, HEAD"));
        }
        // HEAD 的正文抑制与 Content-Length 由 Hyper 按原始 Body 的 size_hint 处理。
        Ok(Response {
            status: 200,
            headers: vec![
                Header {
                    name: "content-type".into(),
                    value: Bytes::from_static(asset.content_type.as_bytes()),
                },
                Header {
                    name: "x-content-type-options".into(),
                    value: Bytes::from_static(b"nosniff"),
                },
            ],
            body: Bytes::from_static(asset.bytes),
        })
    }
}
