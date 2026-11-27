//! 数据库存储标量；精度编码与 UUID 生成只在真实存储边界使用。
pub mod decimal;
use super::{Error, Kind};

pub fn generated_uuid() -> Result<uuid::Uuid, Error> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            Error::new(Kind::InvalidData, "UUID clock precedes Unix epoch").caused_by(error)
        })?;
    let millis = u64::try_from(elapsed.as_millis())
        .ok()
        .filter(|millis| *millis <= 0xffff_ffff_ffff)
        .ok_or_else(|| Error::new(Kind::InvalidData, "UUID timestamp out of range"))?;
    let mut random = [0; 10];
    getrandom::getrandom(&mut random)
        .map_err(|error| Error::new(Kind::InvalidData, format!("UUID entropy failed: {error}")))?;
    Ok(uuid::Builder::from_unix_timestamp_millis(millis, &random).into_uuid())
}
