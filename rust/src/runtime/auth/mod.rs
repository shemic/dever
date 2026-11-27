//! 签名有效只产生 Claims；项目 verify 通过后才建立用户和物理租户身份。
mod access;
mod capability;
mod management;
#[cfg(feature = "http")]
pub mod request;
mod roles;
pub mod schema;
pub mod tenant;
mod token;
use crate::{database, value::secret::Secret};
pub use access::Access;
pub use capability::Namespace;
pub use management::initialize_owner;
pub use roles::{Permission, Role, RoleInfo, Selector};
use std::fmt;

pub struct Provider {
    name: String,
    key: Secret,
    ttl: i64,
}
impl Provider {
    pub fn new(name: String, key: Secret, ttl: i64) -> Result<Self, Error> {
        if !identifier(&name) || key.bytes.len() < 32 || ttl < 1 {
            return Err(Error::InvalidProvider);
        }
        Ok(Self { name, key, ttl })
    }
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    pub subject: String,
    pub session: String,
    pub tenant: Option<String>,
    pub site: String,
}

/// 项目 verify 的结果；不能直接用作已认证上下文。
pub struct Identity {
    pub id: String,
    pub user_id: Option<i64>,
    pub tenant_id: Option<i64>,
}

pub struct Verified {
    provider: String,
    claims: Claims,
    identity: Identity,
}
impl Verified {
    pub fn provider(&self) -> &str {
        &self.provider
    }
    pub fn claims(&self) -> &Claims {
        &self.claims
    }
    pub fn id(&self) -> &str {
        &self.identity.id
    }
    pub fn user(&self) -> Option<i64> {
        self.identity.user_id
    }
    pub fn tenant(&self) -> Option<i64> {
        self.identity.tenant_id
    }
    pub fn site(&self) -> &str {
        &self.claims.site
    }
}

pub async fn authenticate(
    provider: &Provider,
    token: &Secret,
    site: &str,
    now: i64,
    verify: impl AsyncFnOnce(&Claims) -> Result<Identity, Error>,
) -> Result<Verified, Error> {
    let claims = provider.verify_token(token, site, now)?;
    revalidate(provider.name(), claims, verify).await
}

/// 后台 Job 重新核验持久身份；不沿用入队时的认证结果。
pub(crate) async fn revalidate(
    provider: &str,
    claims: Claims,
    verify: impl AsyncFnOnce(&Claims) -> Result<Identity, Error>,
) -> Result<Verified, Error> {
    let identity = verify(&claims).await?;
    if identity.id.is_empty()
        || identity.user_id.is_some_and(|id| id <= 0)
        || identity.tenant_id.is_some_and(|id| id <= 0)
    {
        return Err(Error::Unauthorized);
    }
    Ok(Verified {
        provider: provider.into(),
        claims,
        identity,
    })
}

#[derive(Debug)]
pub enum Error {
    InvalidProvider,
    Invalid,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    Database(database::Error),
}
impl Error {
    pub fn status(&self) -> u16 {
        match self {
            Self::InvalidProvider | Self::Database(_) => 500,
            Self::Invalid => 400,
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::Conflict => 409,
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => error.fmt(out),
            _ => write!(out, "authentication failed ({})", self.status()),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            _ => None,
        }
    }
}
impl From<database::Error> for Error {
    fn from(error: database::Error) -> Self {
        Self::Database(error)
    }
}
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
