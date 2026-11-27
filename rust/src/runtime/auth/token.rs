//! 固定 HS256 协议复用 HMAC/base64/serde，输入不能选择算法或密钥。
use super::{Claims, Error, Provider, identifier};
use crate::value::secret::Secret;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

const HEADER: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Token<T> {
    iss: T,
    aud: T,
    sub: T,
    sid: T,
    tenant: Option<T>,
    iat: i64,
    exp: i64,
}
impl Provider {
    pub fn issue(&self, claims: &Claims, now: i64) -> Result<Secret, Error> {
        if !valid(claims) || now < 0 {
            return Err(Error::Invalid);
        }
        // 签发直接借用现有文本；验签解码后才持有并交付给 Claims。
        let token = Token {
            iss: self.name.as_str(),
            aud: claims.site.as_str(),
            sub: claims.subject.as_str(),
            sid: claims.session.as_str(),
            tenant: claims.tenant.as_deref(),
            iat: now,
            exp: now.checked_add(self.ttl).ok_or(Error::Invalid)?,
        };
        let json = serde_json::to_vec(&token).map_err(|_| Error::Invalid)?;
        let mut signed = Zeroizing::new(format!("{HEADER}.{}", URL_SAFE_NO_PAD.encode(json)));
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key.bytes).unwrap();
        mac.update(signed.as_bytes());
        signed.push('.');
        signed.push_str(&URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()));
        Ok(Secret::from_input(
            std::mem::take(&mut *signed).into_bytes(),
        ))
    }
    pub fn verify_token(&self, token: &Secret, site: &str, now: i64) -> Result<Claims, Error> {
        if token.bytes.len() > 8192 || now < 0 {
            return Err(Error::Unauthorized);
        }
        let encoded = std::str::from_utf8(&token.bytes).map_err(|_| Error::Unauthorized)?;
        let (signed, signature) = encoded.rsplit_once('.').ok_or(Error::Unauthorized)?;
        let (header, payload) = signed.split_once('.').ok_or(Error::Unauthorized)?;
        if header != HEADER {
            return Err(Error::Unauthorized);
        }
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| Error::Unauthorized)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key.bytes).unwrap();
        mac.update(signed.as_bytes());
        mac.verify_slice(&signature)
            .map_err(|_| Error::Unauthorized)?;
        let payload = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| Error::Unauthorized)?;
        let token: Token<String> =
            serde_json::from_slice(&payload).map_err(|_| Error::Unauthorized)?;
        if token.iss != self.name
            || token.aud != site
            || token.iat > now
            || token.exp <= now
            || token.iat < 0
            || token.exp <= token.iat
            || token
                .exp
                .checked_sub(token.iat)
                .is_none_or(|ttl| ttl > self.ttl)
        {
            return Err(Error::Unauthorized);
        }
        let claims = Claims {
            subject: token.sub,
            session: token.sid,
            tenant: token.tenant,
            site: token.aud,
        };
        if !valid(&claims) {
            return Err(Error::Unauthorized);
        }
        Ok(claims)
    }
}
fn valid(claims: &Claims) -> bool {
    let text = |value: &str| !value.is_empty() && value.len() <= 1024;
    text(&claims.subject)
        && text(&claims.session)
        && claims.tenant.as_deref().is_none_or(text)
        && identifier(&claims.site)
}
