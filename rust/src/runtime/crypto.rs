//! 密码学运算直接复用 RustCrypto，不暴露 Secret 字节的通用访问接口。
mod password;
pub use password::{password_hash, password_verify};

use crate::{Bytes, value::secret::Secret};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub fn token(length: i64) -> Result<Secret, String> {
    if !(16..=1024).contains(&length) {
        return Err("token length must be between 16 and 1024 bytes".into());
    }
    // 直接填充最终 Secret；随机源失败时仍由 Zeroizing 清理已写入的部分。
    let mut secret = Secret::from_input(vec![0; length as usize]);
    getrandom::getrandom(&mut secret.bytes)
        .map_err(|error| format!("secure random source unavailable: {error}"))?;
    Ok(secret)
}

pub fn sha256(value: &[u8]) -> Bytes {
    Bytes::copy_from_slice(&Sha256::digest(value))
}

pub fn hmac_sha256(key: &Secret, value: &[u8]) -> Bytes {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key.bytes).expect("HMAC accepts every key length");
    mac.update(value);
    Bytes::copy_from_slice(&mac.finalize().into_bytes())
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.ct_eq(right).into()
}
