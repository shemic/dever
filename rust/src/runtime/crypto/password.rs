//! 保留 Argon2id v19 和原成本；PHC 参数先受限，再进入库的参数构造及验证。

use crate::value::secret::Secret;
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{Error, SaltString},
};

const INVALID_HASH: &str = "invalid or unsupported password hash";

pub fn password_hash(password: &Secret) -> Result<String, &'static str> {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).map_err(|_| "secure random source unavailable")?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| "password hashing failed")?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
        .hash_password(&password.bytes, &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "password hashing failed")
}

pub fn password_verify(password: &Secret, encoded: &str) -> Result<bool, &'static str> {
    if encoded.len() > 256 {
        return Err(INVALID_HASH);
    }
    let hash = PasswordHash::new(encoded).map_err(|_| INVALID_HASH)?;
    if hash.algorithm.as_str() != "argon2id"
        || hash.version != Some(19)
        || hash.salt.is_none()
        || hash.hash.is_none()
    {
        return Err(INVALID_HASH);
    }
    // 0.5.3 的 Params 构造会先计算 p_cost * 8；先界定原始数值，不能事后补查。
    let limits = Params::default();
    let memory = hash.params.get_decimal("m").ok_or(INVALID_HASH)?;
    let time = hash.params.get_decimal("t").ok_or(INVALID_HASH)?;
    let lanes = hash.params.get_decimal("p").ok_or(INVALID_HASH)?;
    if !(Params::MIN_M_COST..=limits.m_cost()).contains(&memory)
        || !(Params::MIN_T_COST..=limits.t_cost()).contains(&time)
        || !(Params::MIN_P_COST..=limits.p_cost()).contains(&lanes)
    {
        return Err(INVALID_HASH);
    }
    let params = Params::try_from(&hash).map_err(|_| INVALID_HASH)?;
    if params.output_len().unwrap_or(Params::DEFAULT_OUTPUT_LEN) > Params::DEFAULT_OUTPUT_LEN
        || !params.keyid().is_empty()
        || !params.data().is_empty()
    {
        return Err(INVALID_HASH);
    }
    match Argon2::default().verify_password(&password.bytes, &hash) {
        Ok(()) => Ok(true),
        Err(Error::Password) => Ok(false),
        Err(_) => Err(INVALID_HASH),
    }
}
